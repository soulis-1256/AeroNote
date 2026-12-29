package app.aeronote

import androidx.compose.ui.text.TextRange
import app.aeronote.ui.components.SelectionDragTracker
import app.aeronote.ui.components.calculateLookaheadScrollDistance
import app.aeronote.ui.components.computeAutoScrolledSelection
import app.aeronote.ui.components.computeEdgeAutoScrollVelocity
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class SelectionAutoScrollTest {

    @Test
    fun lookaheadScroll_ignoresFullDocumentTargetsAndRevealsEdgesWithMargin() {
        // Tall editor body taller than viewport must never jump to top on focus/IME changes.
        assertEquals(0f, calculateLookaheadScrollDistance(0f, 1200f, 600f, 48f), 0.001f)
        // Line comfortably in the middle requires no scroll.
        assertEquals(0f, calculateLookaheadScrollDistance(250f, 40f, 600f, 48f), 0.001f)
        // Line entering bottom margin scrolls down enough to leave 48px lookahead below it.
        assertEquals(28f, calculateLookaheadScrollDistance(540f, 40f, 600f, 48f), 0.001f)
        // Line entering top margin scrolls up enough to leave 48px lookahead above it.
        assertEquals(-28f, calculateLookaheadScrollDistance(20f, 40f, 600f, 48f), 0.001f)
        // Margin clamps on compact viewports so top and bottom zones never overlap.
        assertEquals(0f, calculateLookaheadScrollDistance(40f, 20f, 100f, 60f), 0.001f)
        assertEquals(8f, calculateLookaheadScrollDistance(60f, 20f, 100f, 60f), 0.001f)
    }

    @Test
    fun edgeAutoScrollVelocity_rampsNearEdgesAndRespectsHysteresis() {
        val mid = computeEdgeAutoScrollVelocity(
            handleTop = 260f,
            handleBottom = 300f,
            viewportTop = 0f,
            viewportBottom = 600f,
            hotZone = 100f,
            minSpeed = 150f,
            maxSpeed = 550f,
        )
        assertEquals(0f, mid, 0.001f)

        val gentleDown = computeEdgeAutoScrollVelocity(
            handleTop = 480f,
            handleBottom = 520f,
            viewportTop = 0f,
            viewportBottom = 600f,
            hotZone = 100f,
            minSpeed = 150f,
            maxSpeed = 550f,
        )
        val fastDown = computeEdgeAutoScrollVelocity(
            handleTop = 560f,
            handleBottom = 600f,
            viewportTop = 0f,
            viewportBottom = 600f,
            hotZone = 100f,
            minSpeed = 150f,
            maxSpeed = 550f,
        )
        assertTrue(gentleDown >= 150f && gentleDown < fastDown)
        assertEquals(550f, fastDown, 0.001f)

        val fastUp = computeEdgeAutoScrollVelocity(
            handleTop = 0f,
            handleBottom = 40f,
            viewportTop = 0f,
            viewportBottom = 600f,
            hotZone = 100f,
            minSpeed = 150f,
            maxSpeed = 550f,
        )
        assertEquals(-550f, fastUp, 0.001f)

        // While already scrolling down, 1 line of hysteresis keeps scrolling smoothly mid-line.
        val heldDown = computeEdgeAutoScrollVelocity(
            handleTop = 450f,
            handleBottom = 485f,
            viewportTop = 0f,
            viewportBottom = 600f,
            hotZone = 100f,
            minSpeed = 150f,
            maxSpeed = 550f,
            hysteresis = 40f,
            activeDirection = 1,
        )
        assertEquals(150f, heldDown, 0.001f)

        // Pulling further up exits cleanly.
        val pulledUp = computeEdgeAutoScrollVelocity(
            handleTop = 410f,
            handleBottom = 450f,
            viewportTop = 0f,
            viewportBottom = 600f,
            hotZone = 100f,
            minSpeed = 150f,
            maxSpeed = 550f,
            hysteresis = 40f,
            activeDirection = 1,
        )
        assertEquals(0f, pulledUp, 0.001f)
    }

    @Test
    fun autoScrolledSelection_preservesAnchorAndNeverCollapses() {
        assertEquals(
            TextRange(10, 45),
            computeAutoScrolledSelection(
                anchor = 10,
                nextOffset = 45,
                draggingEnd = true,
                scrollingDown = true,
                textLength = 100,
            ),
        )
        assertEquals(
            TextRange(10, 11),
            computeAutoScrolledSelection(
                anchor = 10,
                nextOffset = 10,
                draggingEnd = true,
                scrollingDown = true,
                textLength = 100,
            ),
        )
        assertEquals(
            TextRange(5, 40),
            computeAutoScrolledSelection(
                anchor = 40,
                nextOffset = 5,
                draggingEnd = false,
                scrollingDown = false,
                textLength = 100,
            ),
        )
        assertNull(
            computeAutoScrolledSelection(
                anchor = 0,
                nextOffset = 0,
                draggingEnd = true,
                scrollingDown = false,
                textLength = 0,
            ),
        )
    }

    @Test
    fun dragTracker_activatesOnlyOnSingleHandleDragAndStopsOnToolbarOrEdit() {
        val tracker = SelectionDragTracker()
        tracker.reset(textLength = 100, selection = TextRange.Zero)

        // Initial long-press word selection moves both endpoints at once -> do not auto-scroll.
        tracker.onStateChanged(100, TextRange(10, 15), toolbarVisible = false)
        assertFalse(tracker.dragging)

        // User lifts finger -> toolbar appears.
        tracker.onToolbarVisibleChanged(true)
        assertFalse(tracker.dragging)

        // User taps Copy -> toolbar hides without changing selection -> never auto-scroll.
        tracker.onToolbarVisibleChanged(false)
        assertFalse(tracker.dragging)

        // User grabs end handle and drags -> end moves while toolbar is hidden -> dragging active!
        tracker.onStateChanged(100, TextRange(10, 22), toolbarVisible = false)
        assertTrue(tracker.dragging)
        assertTrue(tracker.draggingEnd)

        // Auto-scroll advances selection without cancelling active drag.
        tracker.onAutoScrollApplied(TextRange(10, 60))
        tracker.onStateChanged(100, TextRange(10, 60), toolbarVisible = false)
        assertTrue(tracker.dragging)

        // User lifts finger -> floating toolbar reappears -> stops immediately.
        tracker.onToolbarVisibleChanged(true)
        assertFalse(tracker.dragging)

        // Dragging start handle upward tracks start endpoint.
        tracker.onToolbarVisibleChanged(false)
        tracker.onStateChanged(100, TextRange(4, 60), toolbarVisible = false)
        assertTrue(tracker.dragging)
        assertFalse(tracker.draggingEnd)

        // Editing text stops drag immediately.
        tracker.onStateChanged(95, TextRange(4, 55), toolbarVisible = false)
        assertFalse(tracker.dragging)
    }
}
