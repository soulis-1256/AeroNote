package app.aeronote

import app.aeronote.ffi.FfiChecklistItem
import app.aeronote.ffi.FfiNoteSummary
import app.aeronote.ui.state.AeroNoteUiState
import app.aeronote.ui.state.NoteTab
import org.junit.Assert.*
import org.junit.Test

class WidgetLayoutTest {
    private fun summary(id: String, pinned: Boolean, tasks: List<String>) = FfiNoteSummary(
        agentWritten = false,
        id = id,
        title = id,
        filename = "$id.md",
        isPrivate = false,
        done = false,
        pinned = pinned,
        tags = emptyList(),
        createdAtEpochMs = 1L,
        updatedAtEpochMs = 2L,
        preview = "",
        taskDone = 0u,
        taskTotal = tasks.size.toUInt(),
        taskPreviews = tasks.mapIndexed { idx, label -> FfiChecklistItem(idx.toUInt(), false, label) },
        colorIndex = 0u,
        conflictOf = null,
        hasConflict = false,
    )

    @Test fun smallWidgetsPrioritizeCapture() {
        val compact = WidgetLayout(160, 126)
        assertTrue(compact.stackedActions)
        assertFalse(compact.showFeed)
        val short = WidgetLayout(340, 90)
        assertFalse(short.stackedActions)
        assertFalse(short.showFeed)
    }

    @Test fun largerWidgetsAddPreviewsAndPinnedTasks() {
        val medium = WidgetLayout(340, 178)
        assertTrue(medium.showFeed)
        assertFalse(medium.showPreview)
        assertFalse(medium.showTasks)
        val large = WidgetLayout(340, 328)
        assertTrue(large.showTasks && large.showPreview)

        val plainPinned = summary("pinned-plain", pinned = true, tasks = emptyList())
        val unpinnedTasks = summary("unpinned-list", pinned = false, tasks = listOf("Milk"))
        val pinnedTasks = summary("pinned-list", pinned = true, tasks = listOf("Figs", "Basil"))
        val notes = listOf(plainPinned, unpinnedTasks, pinnedTasks)
        assertSame(pinnedTasks, large.checklist(notes))
        assertNull(medium.checklist(notes))
        assertNull(large.checklist(listOf(plainPinned, unpinnedTasks)))
    }

    @Test fun lockingResetsPrivateArchiveAndSearch() {
        val locked = AeroNoteUiState(
            inVault = true, tab = NoteTab.Archive, searchQuery = "sample", tagFilter = "trip",
            bulkSelected = setOf("note"), multiMode = true, archiveCount = 1,
        ).afterLock()
        assertFalse(locked.inVault || locked.multiMode || locked.vaultStatus.unlocked)
        assertTrue(locked.bulkSelected.isEmpty() && locked.searchQuery.isEmpty())
        assertNull(locked.tagFilter)
        assertEquals(0, locked.archiveCount)
        assertEquals(NoteTab.Active, locked.tab)
    }
}
