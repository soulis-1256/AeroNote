package app.aeronote.ui.components

import androidx.compose.ui.text.TextRange

/**
 * Computes scroll distance for `BringIntoViewSpec` with a comfortable lookahead margin so
 * caret movement and selection handle dragging reveal upcoming lines before hitting the edge.
 * Returns `0f` for full-document targets (`size >= containerSize`) so focus/IME changes never
 * jump a tall editor back to the top.
 */
internal fun calculateLookaheadScrollDistance(
    offset: Float,
    size: Float,
    containerSize: Float,
    edgeMargin: Float,
): Float {
    if (containerSize <= 0f || size >= containerSize) return 0f
    val margin = minOf(edgeMargin.coerceAtLeast(0f), (containerSize - size) * 0.35f)
        .coerceAtLeast(0f)
    return when {
        offset < margin -> offset - margin
        offset + size > containerSize - margin -> (offset + size) - (containerSize - margin)
        else -> 0f
    }
}

/**
 * Computes signed vertical auto-scroll velocity (px/sec) when a dragged selection handle enters
 * the top or bottom edge hot zone of the scroll viewport.
 *
 * Positive values scroll down (revealing lines below); negative values scroll up.
 * [hysteresis] widens the active band slightly while already scrolling so crossing a single
 * line height never prematurely cancels continuous scrolling.
 */
internal fun computeEdgeAutoScrollVelocity(
    handleTop: Float,
    handleBottom: Float,
    viewportTop: Float,
    viewportBottom: Float,
    hotZone: Float,
    minSpeed: Float,
    maxSpeed: Float,
    hysteresis: Float = 0f,
    activeDirection: Int = 0,
): Float {
    val viewportHeight = viewportBottom - viewportTop
    if (viewportHeight <= 0f || hotZone <= 0f) return 0f
    val zone = minOf(hotZone, viewportHeight * 0.25f).coerceAtLeast(1f)
    val extra = hysteresis.coerceAtLeast(0f)

    val bottomEntry = viewportBottom - zone
    val bottomKeep = if (activeDirection > 0) bottomEntry - extra else bottomEntry
    if (handleBottom > bottomKeep) {
        val t = ((handleBottom - bottomEntry) / zone).coerceIn(0f, 1f)
        return minSpeed + (maxSpeed - minSpeed) * t * t
    }

    val topEntry = viewportTop + zone
    val topKeep = if (activeDirection < 0) topEntry + extra else topEntry
    if (handleTop < topKeep) {
        val t = ((topEntry - handleTop) / zone).coerceIn(0f, 1f)
        return -(minSpeed + (maxSpeed - minSpeed) * t * t)
    }

    return 0f
}

/**
 * Computes the next non-collapsed selection range after edge auto-scroll samples [nextOffset]
 * for the dragged handle, preventing accidental collapse onto [anchor].
 */
internal fun computeAutoScrolledSelection(
    anchor: Int,
    nextOffset: Int,
    draggingEnd: Boolean,
    scrollingDown: Boolean,
    textLength: Int,
): TextRange? {
    if (textLength <= 0) return null
    val clampedAnchor = anchor.coerceIn(0, textLength)
    var target = nextOffset.coerceIn(0, textLength)
    if (target == clampedAnchor) {
        target = if (scrollingDown) {
            (clampedAnchor + 1).coerceAtMost(textLength)
        } else {
            (clampedAnchor - 1).coerceAtLeast(0)
        }
        if (target == clampedAnchor) return null
    }
    return if (draggingEnd) TextRange(clampedAnchor, target) else TextRange(target, clampedAnchor)
}

/**
 * Tracks whether the user is currently dragging a single selection handle in the editor so
 * continuous edge auto-scroll only runs during active touch drags and stops immediately when
 * the user lifts their finger (floating toolbar appears), edits text, or reverses direction.
 */
internal class SelectionDragTracker {
    var dragging: Boolean = false
        private set
    var draggingEnd: Boolean = true
        private set
    var lastUserMoveDirection: Int = 0
        private set

    private var lastSelection: TextRange = TextRange.Zero
    private var lastTextLength: Int = 0

    fun reset(textLength: Int, selection: TextRange) {
        dragging = false
        draggingEnd = true
        lastUserMoveDirection = 0
        lastSelection = selection
        lastTextLength = textLength
    }

    fun onToolbarVisibleChanged(visible: Boolean) {
        if (visible) {
            dragging = false
            lastUserMoveDirection = 0
        }
    }

    fun onStateChanged(
        textLength: Int,
        selection: TextRange,
        toolbarVisible: Boolean,
    ) {
        if (selection.collapsed || textLength != lastTextLength) {
            dragging = false
            lastUserMoveDirection = 0
            lastTextLength = textLength
            lastSelection = selection
            return
        }
        val startChanged = selection.start != lastSelection.start
        val endChanged = selection.end != lastSelection.end
        if (startChanged xor endChanged) {
            draggingEnd = endChanged
            val delta = if (endChanged) {
                selection.end - lastSelection.end
            } else {
                selection.start - lastSelection.start
            }
            lastUserMoveDirection = when {
                delta > 0 -> 1
                delta < 0 -> -1
                else -> 0
            }
            if (!toolbarVisible) {
                dragging = true
            }
        } else if (startChanged && endChanged) {
            // Both endpoints jumped together (e.g. initial word highlight or Select All).
            dragging = false
            lastUserMoveDirection = 0
        }
        lastTextLength = textLength
        lastSelection = selection
    }

    fun onAutoScrollApplied(selection: TextRange) {
        lastSelection = selection
    }
}
