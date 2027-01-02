package app.aeronote.ui.state

import android.app.Application
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.SystemClock
import android.provider.OpenableColumns
import android.util.Log
import androidx.fragment.app.FragmentActivity
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import app.aeronote.AeroNoteApplication
import app.aeronote.BuildConfig
import app.aeronote.ffi.checkAndroidUpdate
import app.aeronote.data.AndroidPreferences
import app.aeronote.data.BiometricVaultHelper
import app.aeronote.ffi.FfiConflictRecord
import app.aeronote.ffi.FfiEngineEvent
import app.aeronote.ffi.FfiException
import app.aeronote.ffi.FfiNoteAction
import app.aeronote.ffi.FfiActionResult
import app.aeronote.ffi.FfiInlineConflictSegment
import app.aeronote.ffi.FfiInlineConflictView
import app.aeronote.ffi.FfiLocalDevice
import app.aeronote.ffi.FfiNote
import app.aeronote.ffi.FfiNoteFilter
import app.aeronote.ffi.FfiNoteScope
import app.aeronote.ffi.FfiNoteSummary
import app.aeronote.ffi.FfiPeerInfo
import app.aeronote.ffi.FfiPinPairing
import app.aeronote.ffi.FfiQrPairing
import app.aeronote.ffi.FfiSettings
import app.aeronote.ffi.FfiSyncState
import app.aeronote.ffi.FfiTagCount
import app.aeronote.ffi.FfiVaultStatus
import app.aeronote.ffi.AeroNoteBridge
import app.aeronote.ffi.assembleInlineConflict
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import java.util.concurrent.TimeUnit

enum class ScreenRoute {
    Notes,
    Editor,
    VaultGate,
    Sync,
    Settings,
}

enum class NoteTab {
    Active,
    Archive,
}

enum class EditorMode {
    Preview,
    Edit,
    ResolveConflict,
}

data class InlineConflictUiState(
    val view: FfiInlineConflictView,
    val selections: List<List<Boolean>>,
    val returnMode: EditorMode,
    val saving: Boolean = false,
)

class NoticeAction(val label: String, val perform: () -> Unit)

// Intentionally not a data class: reference identity (===) distinguishes repeated toasts
// with identical text when scheduling auto-dismissal and action clicks.
class Notice(val message: String, val action: NoticeAction? = null)

enum class VaultGateMode {
    UnlockOrSetup,
    ChangePinCurrent,
    ChangePinNew,
    ChangePinConfirm,
}

sealed interface ActiveDialog {
    data class EmptyArchive(val ids: List<String>, val private: Boolean, val retained: Int) : ActiveDialog {
        fun message(): String {
            val noun = if (ids.size == 1) "note" else "notes"
            val scope = if (private) "private archived" else "archived"
            val question = "Move ${ids.size} $scope $noun to Trash on all synced devices?"
            return question + when (retained) {
                0 -> ""
                1 -> " One note has different versions and will stay here."
                else -> " $retained notes have different versions and will stay here."
            }
        }
    }
    data object TagFilterSheet : ActiveDialog
    data object AddTag : ActiveDialog
    data class ConfirmDelete(val noteId: String) : ActiveDialog
    data object ConfirmBulkDelete : ActiveDialog
    data object ShowPairing : ActiveDialog
    data class PeerInfo(val peerId: String) : ActiveDialog
    data object ScanQr : ActiveDialog
    data class PairWithPeer(
        val peerId: String,
        val peerName: String,
        val shortId: String,
    ) : ActiveDialog
    data object EditDeviceName : ActiveDialog
    data object AutoLockPicker : ActiveDialog
}

data class AeroNoteUiState(
    val loading: Boolean = true,
    val trash: List<app.aeronote.ffi.FfiTrashItem> = emptyList(),
    val route: ScreenRoute = ScreenRoute.Notes,
    val inVault: Boolean = false,
    val tab: NoteTab = NoteTab.Active,
    val editorMode: EditorMode = EditorMode.Edit,
    val searchQuery: String = "",
    val tagFilter: String? = null,
    val notes: List<FfiNoteSummary> = emptyList(),
    val activeCount: Int = 0,
    val archiveCount: Int = 0,
    val tags: List<FfiTagCount> = emptyList(),
    val activeNote: FfiNote? = null,
    val editorRevision: Long = 0,
    val multiMode: Boolean = false,
    val bulkSelected: Set<String> = emptySet(),
    val vaultStatus: FfiVaultStatus = FfiVaultStatus(
        initialized = false,
        unlocked = false,
        remainingSecs = null,
        autoLockMinutes = 5u,
    ),
    val vaultGateMode: VaultGateMode = VaultGateMode.UnlockOrSetup,
    val vaultReturnRoute: ScreenRoute = ScreenRoute.Notes,
    val vaultPinDraft: String = "",
    val vaultPinConfirm: String = "",
    val vaultSetupConfirming: Boolean = false,
    val vaultBusy: Boolean = false,
    val vaultError: String? = null,
    val createNoteAfterVaultUnlock: Boolean = false,
    val localDevice: FfiLocalDevice? = null,
    val syncRunning: Boolean = false,
    val syncState: FfiSyncState = FfiSyncState.Idle,
    val peers: List<FfiPeerInfo> = emptyList(),
    val conflicts: List<FfiConflictRecord> = emptyList(),
    val inlineConflict: InlineConflictUiState? = null,
    val activeQr: FfiQrPairing? = null,
    val activePin: FfiPinPairing? = null,
    val pairingRemainingSecs: Long = 0,
    val pairBusy: Boolean = false,
    val pairError: String? = null,
    val settings: FfiSettings? = null,
    val appUpdate: AppUpdate = AppUpdate.Idle,
    val androidPrefs: AndroidPreferences = AndroidPreferences(),
    val biometricHardwareAvailable: Boolean = false,
    val batteryUnrestricted: Boolean = false,
    val dialog: ActiveDialog? = null,
    val notice: Notice? = null,
) {
    // Discard the previous collection immediately, before the next asynchronous query.
    fun switchCollection(private: Boolean) = copy(
        inVault = private, tab = NoteTab.Active, notes = emptyList(), tags = emptyList(),
        activeCount = 0, archiveCount = 0, tagFilter = null, searchQuery = "",
        multiMode = false, bulkSelected = emptySet(), dialog = null,
    )

    fun afterLock(): AeroNoteUiState {
        val cleared = if (inVault || activeNote?.isPrivate == true) {
            switchCollection(false).copy(
                route = ScreenRoute.Notes,
                activeNote = null,
                notice = null,
                inlineConflict = null,
                editorMode = if (editorMode == EditorMode.ResolveConflict) EditorMode.Preview else editorMode,
            )
        } else this
        return cleared.copy(trash = emptyList(), vaultStatus = vaultStatus.copy(unlocked = false, remainingSecs = null))
    }

    val isDark: Boolean
        get() = settings?.darkMode ?: false
}

class AeroNoteViewModel(application: Application) : AndroidViewModel(application) {
    private val app = application as AeroNoteApplication
    private val _state = MutableStateFlow(
        AeroNoteUiState(
            biometricHardwareAvailable = BiometricVaultHelper.isBiometricAvailable(application),
            batteryUnrestricted = (application as AeroNoteApplication).isIgnoringBatteryOptimizations(),
        )
    )
    val state: StateFlow<AeroNoteUiState> = _state.asStateFlow()

    @Volatile
    private var bridge: AeroNoteBridge? = null
    private var saveJob: Job? = null

    private var toastJob: Job? = null
    private var isForeground: Boolean = true

    // Strictly track local editor dirtiness so read-only views NEVER write stale copies back
    // to disk or bump HLCs before syncing!
    @Volatile
    private var hasUnsavedLocalEdits: Boolean = false
    @Volatile
    private var dirtyNoteId: String? = null
    // Suppresses redundant "moved/deleted externally" toasts for our own archive/delete calls.
    @Volatile
    private var locallyClosingNoteId: String? = null

    // Pure in-memory draft coordination so blank "New note" drafts never touch disk or flash in lists.
    private val notePersistMutex = Mutex()
    private var activeDraftSession: Long = 0L
    private val materializedDraftIds = mutableMapOf<Long, String>()

    // Minimum visual hold window for explicit manual syncs so sub-10ms LAN syncs still play cleanly.
    @Volatile
    private var syncVisualUntilMs: Long = 0L

    // Monotonic sequence so superseded IO list queries never overwrite newer tab/vault/filter switches.
    private val listLoadSeq = java.util.concurrent.atomic.AtomicLong(0L)

    // Ephemeral in-memory PIN buffers for the 3-step dialpad Change PIN flow.
    private var changePinVerifiedCurrent: String = ""
    private var changePinCandidateNew: String = ""

    private var nextUpdateCheck = 0L

    init {
        viewModelScope.launch {
            app.preferencesStore.preferences.collect { prefs ->
                _state.update { it.copy(androidPrefs = prefs) }
                checkIfDue()
            }
        }
        viewModelScope.launch {
            initializeBridge()
        }
    }

    private suspend fun initializeBridge() {
        val opened = withContext(Dispatchers.IO) {
            app.getOrOpenBridge()
        }
        bridge = opened
        reloadAllSuspend()
        _state.update { it.copy(loading = false) }

        val settings = _state.value.settings
        val autoSync = settings?.autoSyncWifi == true
        val hasRemote = settings?.remoteAddresses?.isNotEmpty() == true
        val hasPaired = _state.value.peers.any { it.paired }
        app.schedulePeriodicSync(autoSync && hasPaired && !app.syncPaused, hasRemote)
        if (autoSync && isForeground && !app.syncPaused) {
            viewModelScope.launch {
                startLanSyncInternal(silent = true)
            }
        }

        // Reactive Rust EngineEvent collector
        viewModelScope.launch(Dispatchers.IO) {
            while (isActive) {
                val ev = opened.nextEvent() ?: break
                handleEngineEvent(ev)
            }
        }

        // 1-second timer for Vault countdown, Pairing QR/PIN countdown, and peer polling
        viewModelScope.launch {
            var tick = 0
            while (isActive) {
                delay(1_000L)
                tick++
                val b = bridge ?: continue
                val st = _state.value

                // Update vault countdown & detect background auto-lock
                if (st.vaultStatus.unlocked) {
                    val freshVault = withContext(Dispatchers.IO) { runCatching { b.vaultStatus() }.getOrNull() }
                    if (freshVault != null) {
                        val justLocked = !freshVault.unlocked
                        _state.update { cur ->
                            if (justLocked) cur.afterLock() else cur.copy(vaultStatus = freshVault)
                        }
                        if (justLocked) {
                            reloadNotesAndTags()
                            showToast("Private notes locked")
                        }
                    }
                }

                // Pairing countdown
                if (st.pairingRemainingSecs > 0) {
                    val nextRem = st.pairingRemainingSecs - 1
                    _state.update { cur ->
                        if (nextRem <= 0) {
                            cur.copy(pairingRemainingSecs = 0, activeQr = null, activePin = null)
                        } else {
                            cur.copy(pairingRemainingSecs = nextRem)
                        }
                    }
                }

                // Refresh mDNS peer list while on Sync screen
                if (st.route == ScreenRoute.Sync && st.syncRunning && tick % 2 == 0) {
                    val peers = withContext(Dispatchers.IO) { runCatching { b.listPeers() }.getOrNull() }
                    val conflicts = withContext(Dispatchers.IO) { runCatching { b.listConflicts() }.getOrNull() }
                    if (peers != null || conflicts != null) {
                        _state.update { cur ->
                            cur.copy(
                                peers = peers ?: cur.peers,
                                conflicts = conflicts ?: cur.conflicts,
                                syncState = resolveDisplayedSyncState(cur.syncState, b.syncState()),
                            )
                        }
                    }
                }
            }
        }
    }

    fun onForegroundChanged(foreground: Boolean) {
        isForeground = foreground
        app.foreground = foreground
        checkIfDue()
        val b = bridge ?: return
        if (foreground) {
            val available = BiometricVaultHelper.isBiometricAvailable(app)
            val unrestricted = app.isIgnoringBatteryOptimizations()
            _state.update {
                it.copy(
                    biometricHardwareAvailable = available,
                    batteryUnrestricted = unrestricted,
                )
            }
            if (_state.value.settings?.autoSyncWifi == true || _state.value.syncRunning) {
                if (!app.syncPaused) app.multicastController.acquire()
                if (_state.value.settings?.autoSyncWifi == true && !app.syncPaused) {
                    viewModelScope.launch { startLanSyncInternal(silent = true) }
                }
            }
        } else {
            b.pauseScheduler()
            // Release battery-consuming MulticastLock when app is backgrounded
            app.multicastController.release()
            viewModelScope.launch(Dispatchers.IO) {
                flushPendingEdits()
                val active = _state.value.activeNote
                if (active != null && active.id != DRAFT_NOTE_ID && !active.isPrivate && active.title.isNotBlank()) {
                    runCatching { b.renameIfUntitled(active.id) }
                }
                val canBackgroundSync =
                    !app.syncPaused &&
                        _state.value.settings?.autoSyncWifi == true &&
                        _state.value.peers.any { it.paired }
                if (canBackgroundSync) {
                    scheduleDebouncedAutoSync()
                } else if (!app.foreground) {
                    app.syncMutex.withLock {
                        if (!app.foreground) b.stopLanSync()
                    }
                }
            }
        }
    }

    private suspend fun handleEngineEvent(event: FfiEngineEvent) {
        when (event) {
            is FfiEngineEvent.NoteCreated,
            is FfiEngineEvent.NoteUpdated,
            is FfiEngineEvent.NoteDeleted,
            is FfiEngineEvent.ExternalChangeReloaded,
            is FfiEngineEvent.IndexRebuilt,
            -> {
                reloadNotesAndTags()
                app.refreshWidgets()
                when (event) {
                    is FfiEngineEvent.NoteUpdated,
                    is FfiEngineEvent.ExternalChangeReloaded,
                    -> {
                        val updatedId = when (event) {
                            is FfiEngineEvent.NoteUpdated -> event.id
                            is FfiEngineEvent.ExternalChangeReloaded -> event.id
                        }
                        val active = _state.value.activeNote
                        if (active?.id == updatedId && !hasUnsavedLocalEdits) {
                            val refreshed = withContext(Dispatchers.IO) {
                                runCatching { bridge?.getNote(updatedId) }.getOrNull()
                            }
                            if (refreshed != null) {
                                val movedTabs = refreshed.done != active.done
                                if (movedTabs && _state.value.route == ScreenRoute.Editor &&
                                    locallyClosingNoteId != updatedId
                                ) {
                                    hasUnsavedLocalEdits = false
                                    dirtyNoteId = null
                                    _state.update { cur ->
                                        if (cur.activeNote?.id == updatedId) {
                                            cur.copy(
                                                activeNote = null,
                                                inlineConflict = null,
                                                dialog = null,
                                                route = ScreenRoute.Notes,
                                            )
                                        } else {
                                            cur
                                        }
                                    }
                                    val title = refreshed.title.ifBlank { active.title }
                                    showToast(
                                        formatNoteToast(
                                            title,
                                            if (refreshed.done) "moved to Archive" else "moved to Active",
                                        )
                                    )
                                } else if (!movedTabs) {
                                    val contentChanged =
                                        refreshed.title != active.title ||
                                            !canonicalBodyEquals(refreshed.body, active.body)
                                    _state.update { cur ->
                                        if (cur.activeNote?.id == updatedId && !hasUnsavedLocalEdits) {
                                            cur.copy(
                                                activeNote = refreshed,
                                                editorRevision = if (contentChanged) cur.editorRevision + 1 else cur.editorRevision,
                                            )
                                        } else {
                                            cur
                                        }
                                    }
                                }
                            }
                        }
                    }
                    is FfiEngineEvent.NoteDeleted -> {
                        val active = _state.value.activeNote
                        if (active?.id == event.id) {
                            val notifyRemote = _state.value.route == ScreenRoute.Editor &&
                                locallyClosingNoteId != event.id
                            hasUnsavedLocalEdits = false
                            dirtyNoteId = null
                            _state.update { cur ->
                                cur.copy(
                                    activeNote = null,
                                    inlineConflict = null,
                                    dialog = null,
                                    route = if (cur.route == ScreenRoute.Editor) ScreenRoute.Notes else cur.route,
                                )
                            }
                            if (notifyRemote) {
                                showToast(formatNoteToast(active.title, "was deleted"))
                            }
                        }
                    }
                    else -> Unit
                }
            }
            FfiEngineEvent.VaultLocked -> {
                _state.update { it.afterLock() }
                reloadAll()
            }
            FfiEngineEvent.VaultUnlocked -> reloadAll()
            is FfiEngineEvent.ConflictDetected,
            is FfiEngineEvent.ConflictResolved,
            -> { reloadSyncAndConflicts(); reloadNotesAndTags() }
            is FfiEngineEvent.SyncStatusChanged -> {
                _state.update { cur ->
                    cur.copy(syncState = resolveDisplayedSyncState(cur.syncState, event.status))
                }
            }
            is FfiEngineEvent.PeerUpdated -> reloadSyncAndConflicts()
        }
        if (event !is FfiEngineEvent.SyncStatusChanged) refreshReview()
    }

    private suspend fun refreshReview() {
        val b = bridge ?: return
        val review = _state.value.inlineConflict ?: return
        if (review.saving) return
        withContext(Dispatchers.IO) {
            val current = runCatching { b.inlineConflictView(review.view.noteId) }.getOrNull() ?: return@withContext
            if (current.revision == review.view.revision) return@withContext
            val note = runCatching { b.getNote(current.noteId) }.getOrNull() ?: return@withContext
            val conflicts = runCatching { b.listConflicts() }.getOrNull() ?: return@withContext

            val before = _state.value
            if (before.inlineConflict?.view !== review.view || before.inlineConflict.saving) return@withContext
            _state.update { cur ->
                if (cur.inlineConflict?.view !== review.view || cur.inlineConflict.saving) {
                    cur
                } else {
                    cur.copy(
                        inlineConflict = null,
                        editorMode = review.returnMode,
                        activeNote = note,
                        editorRevision = cur.editorRevision + 1,
                        conflicts = conflicts,
                    )
                }
            }
            val notice = if (current.conflictNoteIds.isEmpty()) {
                "Conflict resolved on another device"
            } else {
                "Note changed. Review the new differences."
            }
            showToast(notice)
        }
    }

    private fun resolveDisplayedSyncState(
        current: FfiSyncState,
        incoming: FfiSyncState,
    ): FfiSyncState {
        val holding = SystemClock.elapsedRealtime() < syncVisualUntilMs
        if (holding && current is FfiSyncState.Syncing && incoming !is FfiSyncState.Syncing) {
            return current
        }
        return incoming
    }

    fun reloadAll() {
        viewModelScope.launch {
            reloadAllSuspend()
        }
    }

    private suspend fun reloadAllSuspend() {
        val b = bridge ?: return
        withContext(Dispatchers.IO) {
            val settings = runCatching { b.getSettings() }.getOrNull()
            val localDevice = runCatching { b.localDeviceInfo() }.getOrNull()
            val vault = runCatching { b.vaultStatus() }.getOrNull()
            val peers = runCatching { b.listPeers() }.getOrDefault(emptyList())
            val conflicts = runCatching { b.listConflicts() }.getOrDefault(emptyList())
            val running = b.isLanSyncRunning()
            val syncState = b.syncState()

            _state.update { cur ->
                cur.copy(
                    settings = settings ?: cur.settings,
                    localDevice = localDevice ?: cur.localDevice,
                    vaultStatus = vault ?: cur.vaultStatus,
                    peers = peers,
                    conflicts = conflicts,
                    syncRunning = running,
                    syncState = resolveDisplayedSyncState(cur.syncState, syncState),
                )
            }
            reloadNotesAndTags()
        }
    }

    private suspend fun reloadSyncAndConflicts() {
        val b = bridge ?: return
        withContext(Dispatchers.IO) {
            val peers = runCatching { b.listPeers() }.getOrDefault(emptyList())
            val conflicts = runCatching { b.listConflicts() }.getOrDefault(emptyList())
            val engineSyncState = b.syncState()
            _state.update { cur ->
                cur.copy(
                    peers = peers,
                    conflicts = conflicts,
                    syncRunning = b.isLanSyncRunning(),
                    syncState = resolveDisplayedSyncState(cur.syncState, engineSyncState),
                )
            }
        }
    }

    private data class CollectionTarget(
        val inVault: Boolean,
        val tab: NoteTab,
        val searchQuery: String,
        val tagFilter: String?,
        val clearMulti: Boolean = false,
        val closeDialog: Boolean = false,
        val targetRoute: ScreenRoute? = null,
    )

    private suspend fun reloadNotesAndTags(target: CollectionTarget? = null) {
        val b = bridge ?: return
        val seq = listLoadSeq.incrementAndGet()
        val st = _state.value
        val nextInVault = target?.inVault ?: st.inVault
        val nextTab = target?.tab ?: st.tab
        val nextQuery = target?.searchQuery ?: st.searchQuery
        val nextTag = if (target != null) target.tagFilter else st.tagFilter
        val scope = if (nextInVault && st.vaultStatus.unlocked) {
            FfiNoteScope.PRIVATE_ONLY
        } else {
            FfiNoteScope.PUBLIC_ONLY
        }
        // Keep showing the current list until its replacement is ready so headings and empty states
        // never flash ahead of the new collection.
        val activeFilter = FfiNoteFilter(
            scope = scope,
            done = false,
            tag = nextTag,
            query = nextQuery.takeIf { it.isNotBlank() },
        )
        val doneFilter = activeFilter.copy(done = true)
        withContext(Dispatchers.IO) {
            val activeNotes = runCatching { b.listNotes(activeFilter) }.getOrDefault(emptyList())
            val doneNotes = runCatching { b.listNotes(doneFilter) }.getOrDefault(emptyList())
            val notes = if (nextTab == NoteTab.Archive) doneNotes else activeNotes
            val conflicts = runCatching { b.listConflicts() }.getOrNull()
            val tags = runCatching { b.listTags(scope) }.getOrDefault(emptyList())
            val vault = runCatching { b.vaultStatus() }.getOrNull()
            _state.update { cur ->
                if (seq != listLoadSeq.get()) return@update cur
                if (nextInVault && vault?.unlocked != true) return@update cur
                if (target != null) {
                    if (target.targetRoute == null && cur.route != ScreenRoute.Notes) return@update cur
                    cur.copy(
                        route = target.targetRoute ?: cur.route,
                        inVault = nextInVault,
                        tab = nextTab,
                        searchQuery = nextQuery,
                        tagFilter = nextTag,
                        multiMode = if (target.clearMulti) false else cur.multiMode,
                        bulkSelected = if (target.clearMulti) emptySet() else cur.bulkSelected,
                        dialog = if (target.closeDialog) null else cur.dialog,
                        notes = notes,
                        conflicts = conflicts ?: cur.conflicts,
                        activeCount = activeNotes.size,
                        archiveCount = doneNotes.size,
                        tags = tags,
                        vaultStatus = vault ?: cur.vaultStatus,
                    )
                } else {
                    if (cur.inVault != st.inVault || cur.tab != st.tab ||
                        cur.searchQuery != st.searchQuery || cur.tagFilter != st.tagFilter
                    ) return@update cur
                    cur.copy(
                        notes = notes,
                        conflicts = conflicts ?: cur.conflicts,
                        activeCount = activeNotes.size,
                        archiveCount = doneNotes.size,
                        tags = tags,
                        vaultStatus = vault ?: cur.vaultStatus,
                    )
                }
            }
        }
    }

    // -------------------------------------------------------------------------
    // Navigation & Filtering
    // -------------------------------------------------------------------------

    fun navigateTo(route: ScreenRoute) {
        when (route) {
            ScreenRoute.VaultGate -> openVault()
            ScreenRoute.Notes -> {
                val active = _state.value.activeNote
                val willReload = active != null &&
                    (active.id != DRAFT_NOTE_ID || active.title.isNotBlank() || active.body.isNotBlank())
                leaveActiveNote(targetRoute = ScreenRoute.Notes)
                if (!willReload) {
                    viewModelScope.launch { reloadNotesAndTags() }
                }
            }
            ScreenRoute.Sync -> {
                leaveActiveNote(targetRoute = ScreenRoute.Sync, clearMulti = true)
                viewModelScope.launch { reloadSyncAndConflicts() }
            }
            ScreenRoute.Settings -> {
                leaveActiveNote(targetRoute = ScreenRoute.Settings, clearMulti = true)
                reloadAll()
            }
            ScreenRoute.Editor -> {
                _state.update { it.copy(route = ScreenRoute.Editor, dialog = null) }
            }
        }
    }

    fun exitVaultToPublic() {
        finalizeCurrentNoteTitle()
        viewModelScope.launch {
            reloadNotesAndTags(
                CollectionTarget(
                    inVault = false,
                    tab = NoteTab.Active,
                    searchQuery = "",
                    tagFilter = null,
                    clearMulti = true,
                    closeDialog = true,
                    targetRoute = ScreenRoute.Notes,
                )
            )
        }
    }

    fun openVault(createAfterUnlock: Boolean = false) {
        val st = _state.value
        if (st.vaultStatus.unlocked) {
            if (createAfterUnlock) {
                _state.update { it.switchCollection(true).copy(route = ScreenRoute.Notes) }
                createNote(private = true, checklist = false)
            } else {
                viewModelScope.launch {
                    reloadNotesAndTags(
                        CollectionTarget(
                            inVault = true,
                            tab = NoteTab.Active,
                            searchQuery = "",
                            tagFilter = null,
                            clearMulti = true,
                            closeDialog = true,
                            targetRoute = ScreenRoute.Notes,
                        )
                    )
                }
            }
        } else {
            changePinVerifiedCurrent = ""
            changePinCandidateNew = ""
            _state.update {
                it.copy(
                    route = ScreenRoute.VaultGate,
                    vaultGateMode = VaultGateMode.UnlockOrSetup,
                    vaultReturnRoute = ScreenRoute.Notes,
                    vaultPinDraft = "",
                    vaultPinConfirm = "",
                    vaultSetupConfirming = false,
                    vaultError = null,
                    createNoteAfterVaultUnlock = createAfterUnlock,
                    dialog = null,
                )
            }
        }
    }

    fun openChangePin() {
        changePinVerifiedCurrent = ""
        changePinCandidateNew = ""
        _state.update {
            it.copy(
                route = ScreenRoute.VaultGate,
                vaultGateMode = VaultGateMode.ChangePinCurrent,
                vaultReturnRoute = ScreenRoute.Settings,
                vaultPinDraft = "",
                vaultPinConfirm = "",
                vaultSetupConfirming = false,
                vaultBusy = false,
                vaultError = null,
                dialog = null,
            )
        }
    }

    fun onBackPressed(): Boolean {
        val st = _state.value
        if (st.dialog != null) {
            closeDialog()
            return true
        }
        if (st.multiMode) {
            clearMultiSelect()
            return true
        }
        return when (st.route) {
            ScreenRoute.Editor -> {
                if (st.editorMode == EditorMode.ResolveConflict) {
                    cancelResolveConflict()
                } else {
                    closeEditor()
                }
                true
            }
            ScreenRoute.VaultGate -> {
                changePinVerifiedCurrent = ""
                changePinCandidateNew = ""
                val target = if (st.vaultGateMode == VaultGateMode.UnlockOrSetup) {
                    ScreenRoute.Notes
                } else {
                    st.vaultReturnRoute
                }
                _state.update {
                    it.copy(
                        route = target,
                        vaultGateMode = VaultGateMode.UnlockOrSetup,
                        vaultPinDraft = "",
                        vaultPinConfirm = "",
                        vaultSetupConfirming = false,
                        vaultBusy = false,
                        vaultError = null,
                    )
                }
                true
            }
            ScreenRoute.Sync, ScreenRoute.Settings -> {
                _state.update { it.copy(route = ScreenRoute.Notes, vaultError = null) }
                true
            }
            ScreenRoute.Notes -> {
                if (st.searchQuery.isNotEmpty() || st.tagFilter != null) {
                    clearFilters()
                    true
                } else if (st.tab == NoteTab.Archive) {
                    setTab(NoteTab.Active)
                    true
                } else if (st.inVault) {
                    exitVaultToPublic()
                    true
                } else {
                    false
                }
            }
        }
    }

    fun setTab(tab: NoteTab) {
        val st = _state.value
        viewModelScope.launch {
            reloadNotesAndTags(
                CollectionTarget(
                    inVault = st.inVault,
                    tab = tab,
                    searchQuery = "",
                    tagFilter = null,
                    clearMulti = true,
                    closeDialog = true,
                )
            )
        }
    }

    fun setSearchQuery(query: String) {
        _state.update {
            it.copy(searchQuery = query, multiMode = false, bulkSelected = emptySet())
        }
        viewModelScope.launch { reloadNotesAndTags() }
    }

    fun setTagFilter(tag: String?) {
        val st = _state.value
        _state.update { it.copy(dialog = null) }
        viewModelScope.launch {
            reloadNotesAndTags(
                CollectionTarget(
                    inVault = st.inVault,
                    tab = st.tab,
                    searchQuery = st.searchQuery,
                    tagFilter = tag,
                    clearMulti = true,
                    closeDialog = true,
                )
            )
        }
    }

    fun clearFilters() {
        val st = _state.value
        viewModelScope.launch {
            reloadNotesAndTags(
                CollectionTarget(
                    inVault = st.inVault,
                    tab = st.tab,
                    searchQuery = "",
                    tagFilter = null,
                    clearMulti = true,
                )
            )
        }
    }

    // -------------------------------------------------------------------------
    // Notes CRUD & Editor
    // -------------------------------------------------------------------------

    suspend fun prepareForWidget() {
        flushPendingEdits()
        val leavingVault = _state.value.inVault
        _state.update { cur ->
            if (leavingVault) {
                cur.switchCollection(false)
            } else {
                cur.copy(
                    inVault = false,
                    tab = NoteTab.Active,
                    searchQuery = "",
                    tagFilter = null,
                    multiMode = false,
                    bulkSelected = emptySet(),
                    dialog = null,
                )
            }
        }
        reloadNotesAndTags()
    }

    fun openNote(noteId: String) {
        val b = bridge ?: return
        if (locallyClosingNoteId == noteId) locallyClosingNoteId = null
        val prev = _state.value.activeNote
        val prevSession = activeDraftSession
        if (prev != null && prev.id != noteId && prev.title.isBlank() && prev.body.isBlank()) {
            saveJob?.cancel()
            hasUnsavedLocalEdits = false
            dirtyNoteId = null
            activeDraftSession += 1
            if (prev.id != DRAFT_NOTE_ID) {
                removeNoteFromStateSynchronously(prev)
            }
            viewModelScope.launch(Dispatchers.IO) {
                notePersistMutex.withLock {
                    val persistedId = if (prev.id == DRAFT_NOTE_ID) {
                        materializedDraftIds.remove(prevSession)
                    } else {
                        prev.id
                    }
                    if (persistedId != null) {
                        runCatching { b.deleteNote(persistedId) }
                        scheduleDebouncedAutoSync()
                        reloadNotesAndTags()
                    }
                }
            }
        }
        viewModelScope.launch(Dispatchers.IO) {
            flushPendingEdits()
            runCatching { b.getNote(noteId) }
                .onSuccess { note ->
                    hasUnsavedLocalEdits = false
                    dirtyNoteId = null
                    if (note.isPrivate) b.touchVaultActivity()
                    _state.update {
                        it.copy(
                            activeNote = note,
                            editorRevision = it.editorRevision + 1,
                            editorMode = if (it.settings?.previewOnOpen == true) EditorMode.Preview else EditorMode.Edit,
                            inlineConflict = null,
                            route = ScreenRoute.Editor,
                            dialog = null,
                        )
                    }
                }
                .onFailure { showToast("Could not open note: ${it.friendlyMessage()}") }
        }
    }

    fun createNote(private: Boolean, checklist: Boolean) {
        val b = bridge ?: return
        if (private && !_state.value.vaultStatus.unlocked) {
            openVault(createAfterUnlock = true)
            return
        }
        if (!checklist) {
            saveJob?.cancel()
            hasUnsavedLocalEdits = false
            dirtyNoteId = null
            activeDraftSession += 1
            val nowMs = System.currentTimeMillis()
            val draft = FfiNote(
                id = DRAFT_NOTE_ID,
                title = "",
                body = "",
                filename = "",
                isPrivate = private,
                done = false,
                pinned = false,
                tags = emptyList(),
                createdAtEpochMs = nowMs,
                updatedAtEpochMs = nowMs,
                colorIndex = 0u,
                wordCount = 0u,
                readingTimeMinutes = 0u,
                conflictOf = null,
                hasConflict = false,
            )
            _state.update { cur ->
                val base = if (cur.inVault != private) cur.switchCollection(private) else cur
                base.copy(
                    inVault = private,
                    tab = NoteTab.Active,
                    searchQuery = "",
                    tagFilter = null,
                    multiMode = false,
                    bulkSelected = emptySet(),
                    activeNote = draft,
                    editorRevision = cur.editorRevision + 1,
                    editorMode = EditorMode.Edit,
                    route = ScreenRoute.Editor,
                    dialog = null,
                )
            }
            // Keep the underlying collection synchronized with (private, Active, no filters)
            // so backing out of an untouched blank draft never reveals an empty or stale list.
            viewModelScope.launch { reloadNotesAndTags() }
            return
        }

        activeDraftSession += 1
        viewModelScope.launch(Dispatchers.IO) {
            runCatching {
                b.createNote(
                    title = "",
                    body = "- [ ] ",
                    tags = emptyList(),
                    private = private,
                )
            }.onSuccess { note ->
                _state.update {
                    it.copy(
                        inVault = private,
                        tab = NoteTab.Active,
                        searchQuery = "",
                        tagFilter = null,
                        activeNote = note,
                        editorRevision = it.editorRevision + 1,
                        editorMode = EditorMode.Edit,
                        route = ScreenRoute.Editor,
                        dialog = null,
                    )
                }
                reloadNotesAndTags()
                scheduleDebouncedAutoSync()
            }.onFailure {
                showToast("Failed to create note: ${it.friendlyMessage()}")
            }
        }
    }

    private suspend fun persistDraftLocked(
        b: AeroNoteBridge,
        session: Long,
        title: String,
        body: String,
        tags: List<String>,
        pinned: Boolean,
        private: Boolean,
    ): FfiNote {
        val existingId = materializedDraftIds[session]
        if (existingId != null) {
            return b.updateNote(id = existingId, title = title, body = body)
        }
        var created = b.createDraftNote(
            title = title,
            body = body,
            tags = tags,
            private = private,
        )
        if (pinned) {
            created = runCatching { b.setPin(created.id, true) }.getOrDefault(created)
        }
        materializedDraftIds[session] = created.id
        if (session == activeDraftSession) {
            if (dirtyNoteId == DRAFT_NOTE_ID) {
                dirtyNoteId = created.id
            }
            _state.update { st ->
                if (st.activeNote?.id == DRAFT_NOTE_ID) {
                    st.copy(
                        activeNote = st.activeNote.copy(
                            id = created.id,
                            filename = created.filename,
                            colorIndex = created.colorIndex,
                            createdAtEpochMs = created.createdAtEpochMs,
                            updatedAtEpochMs = created.updatedAtEpochMs,
                            wordCount = created.wordCount,
                            readingTimeMinutes = created.readingTimeMinutes,
                        )
                    )
                } else {
                    st
                }
            }
        }
        return created
    }

    fun setEditorMode(mode: EditorMode) {
        if (mode == EditorMode.Preview) {
            finalizeCurrentNoteTitle()
        }
        _state.update {
            it.copy(
                editorMode = mode,
                inlineConflict = if (mode == EditorMode.ResolveConflict) it.inlineConflict else null,
            )
        }
    }

    fun onNoteEdited(title: String, body: String) {
        val cur = _state.value.activeNote ?: return
        if (cur.title == title && cur.body == body) return
        val isDraft = cur.id == DRAFT_NOTE_ID
        val session = activeDraftSession
        val editedId = cur.id
        val words = countWords(title, body)
        // Optimistic UI update without bumping editorRevision (preserves cursor & IME composition!)
        _state.update { st ->
            val live = st.activeNote ?: return@update st
            st.copy(activeNote = live.copy(title = title, body = body, wordCount = words))
        }
        if (isDraft && title.isBlank() && body.isBlank()) {
            saveJob?.cancel()
            hasUnsavedLocalEdits = false
            dirtyNoteId = null
            return
        }
        hasUnsavedLocalEdits = true
        dirtyNoteId = editedId
        saveJob?.cancel()
        saveJob = viewModelScope.launch(Dispatchers.IO) {
            delay(220L)
            val b = bridge ?: return@launch
            notePersistMutex.withLock {
                if (isDraft) {
                    if (session != activeDraftSession) return@withLock
                    val live = _state.value.activeNote ?: return@withLock
                    if (live.title.isBlank() && live.body.isBlank()) return@withLock
                    runCatching {
                        persistDraftLocked(
                            b = b,
                            session = session,
                            title = live.title,
                            body = live.body,
                            tags = live.tags,
                            pinned = live.pinned,
                            private = live.isPrivate,
                        )
                    }.onSuccess { saved ->
                        val latest = _state.value.activeNote
                        if (latest == null || (latest.id == saved.id && latest.title == live.title && latest.body == live.body)) {
                            hasUnsavedLocalEdits = false
                            if (dirtyNoteId == saved.id || dirtyNoteId == DRAFT_NOTE_ID) dirtyNoteId = null
                        }
                        if (saved.isPrivate) b.touchVaultActivity()
                        reloadNotesAndTags()
                        scheduleDebouncedAutoSync()
                    }.onFailure {
                        showToast("Save failed: ${it.friendlyMessage()}")
                    }
                    return@withLock
                }

                runCatching {
                    b.updateNote(id = editedId, title = title, body = body)
                }.onSuccess { saved ->
                    val latest = _state.value.activeNote
                    if (latest == null || (latest.id == editedId && latest.title == title && latest.body == body)) {
                        hasUnsavedLocalEdits = false
                        if (dirtyNoteId == editedId) dirtyNoteId = null
                    }
                    if (saved.isPrivate) b.touchVaultActivity()
                    _state.update { st ->
                        if (st.activeNote?.id == saved.id) {
                            st.copy(
                                activeNote = st.activeNote.copy(
                                    filename = saved.filename,
                                    updatedAtEpochMs = saved.updatedAtEpochMs,
                                    wordCount = saved.wordCount,
                                    readingTimeMinutes = saved.readingTimeMinutes,
                                )
                            )
                        } else st
                    }
                    reloadNotesAndTags()
                    scheduleDebouncedAutoSync()
                }.onFailure {
                    showToast("Save failed: ${it.friendlyMessage()}")
                }
            }
        }
    }

    private fun removeNoteFromStateSynchronously(note: FfiNote) {
        _state.update { cur ->
            val filtered = cur.notes.filterNot { it.id == note.id }
            if (filtered.size == cur.notes.size) {
                cur
            } else {
                cur.copy(
                    notes = filtered,
                    activeCount = if (!note.done) (cur.activeCount - 1).coerceAtLeast(0) else cur.activeCount,
                    archiveCount = if (note.done) (cur.archiveCount - 1).coerceAtLeast(0) else cur.archiveCount,
                )
            }
        }
    }

    private fun leaveActiveNote(targetRoute: ScreenRoute, clearMulti: Boolean = false) {
        val closing = _state.value.activeNote
        val closingSession = activeDraftSession
        val wasDirty = hasUnsavedLocalEdits && dirtyNoteId == closing?.id
        saveJob?.cancel()
        hasUnsavedLocalEdits = false
        dirtyNoteId = null
        activeDraftSession += 1

        val isEmpty = closing != null && closing.title.isBlank() && closing.body.isBlank()
        _state.update { cur ->
            val filteredNotes = if (isEmpty && closing.id != DRAFT_NOTE_ID) {
                cur.notes.filterNot { it.id == closing.id }
            } else {
                cur.notes
            }
            val removed = filteredNotes.size != cur.notes.size
            cur.copy(
                route = targetRoute,
                activeNote = null,
                dialog = null,
                notes = filteredNotes,
                activeCount = if (removed && closing != null && !closing.done) {
                    (cur.activeCount - 1).coerceAtLeast(0)
                } else cur.activeCount,
                archiveCount = if (removed && closing != null && closing.done) {
                    (cur.archiveCount - 1).coerceAtLeast(0)
                } else cur.archiveCount,
                multiMode = if (clearMulti) false else cur.multiMode,
                bulkSelected = if (clearMulti) emptySet() else cur.bulkSelected,
            )
        }

        if (closing == null) return
        val b = bridge ?: return
        viewModelScope.launch(Dispatchers.IO) {
            var shouldReload = false
            var shouldSync = false
            notePersistMutex.withLock {
                val persistedId = if (closing.id == DRAFT_NOTE_ID) {
                    materializedDraftIds.remove(closingSession)
                } else {
                    closing.id
                }
                if (isEmpty) {
                    if (persistedId != null) {
                        runCatching { b.deleteNote(persistedId) }
                        shouldReload = true
                        shouldSync = true
                    }
                } else if (persistedId == null) {
                    runCatching {
                        val created = b.createNote(
                            title = closing.title,
                            body = closing.body,
                            tags = closing.tags,
                            private = closing.isPrivate,
                        )
                        if (closing.pinned) {
                            runCatching { b.setPin(created.id, true) }
                        }
                    }
                    shouldReload = true
                    shouldSync = true
                } else {
                    runCatching {
                        if (wasDirty) {
                            b.updateNote(persistedId, closing.title, closing.body)
                            shouldSync = true
                        }
                        if (!closing.isPrivate && closing.title.isNotBlank()) {
                            b.renameIfUntitled(persistedId)
                        }
                    }
                    shouldReload = true
                }
            }
            if (shouldReload) reloadNotesAndTags()
            if (shouldSync) scheduleDebouncedAutoSync()
        }
    }

    fun closeEditor() {
        _state.update { it.copy(inlineConflict = null) }
        leaveActiveNote(targetRoute = ScreenRoute.Notes)
    }

    private suspend fun flushPendingEdits() {
        val b = bridge ?: return
        val active = _state.value.activeNote ?: return
        val session = activeDraftSession
        if (active.id == DRAFT_NOTE_ID) {
            if (active.title.isBlank() && active.body.isBlank()) return
            saveJob?.cancel()
            withContext(Dispatchers.IO) {
                notePersistMutex.withLock {
                    if (session != activeDraftSession) return@withLock
                    runCatching {
                        persistDraftLocked(
                            b = b,
                            session = session,
                            title = active.title,
                            body = active.body,
                            tags = active.tags,
                            pinned = active.pinned,
                            private = active.isPrivate,
                        )
                    }.onSuccess { saved ->
                        val latest = _state.value.activeNote
                        if (latest == null || (latest.id == saved.id && latest.title == active.title && latest.body == active.body)) {
                            hasUnsavedLocalEdits = false
                            if (dirtyNoteId == saved.id || dirtyNoteId == DRAFT_NOTE_ID) dirtyNoteId = null
                        }
                    }
                }
            }
            return
        }
        if (!hasUnsavedLocalEdits || dirtyNoteId != active.id) return
        saveJob?.cancel()
        val title = active.title
        val body = active.body
        withContext(Dispatchers.IO) {
            notePersistMutex.withLock {
                runCatching { b.updateNote(active.id, title, body) }
                    .onSuccess {
                        val latest = _state.value.activeNote
                        if (latest == null || (latest.id == active.id && latest.title == title && latest.body == body)) {
                            hasUnsavedLocalEdits = false
                            if (dirtyNoteId == active.id) dirtyNoteId = null
                        }
                    }
            }
        }
    }

    private fun finalizeCurrentNoteTitle() {
        val b = bridge ?: return
        val active = _state.value.activeNote ?: return
        val session = activeDraftSession
        if (active.id == DRAFT_NOTE_ID) {
            if (active.title.isBlank() && active.body.isBlank()) return
            saveJob?.cancel()
            viewModelScope.launch(Dispatchers.IO) {
                notePersistMutex.withLock {
                    if (session != activeDraftSession) return@withLock
                    runCatching {
                        persistDraftLocked(
                            b = b,
                            session = session,
                            title = active.title,
                            body = active.body,
                            tags = active.tags,
                            pinned = active.pinned,
                            private = active.isPrivate,
                        )
                    }.onSuccess { saved ->
                        val latest = _state.value.activeNote
                        if (latest == null || (latest.id == saved.id && latest.title == active.title && latest.body == active.body)) {
                            hasUnsavedLocalEdits = false
                            if (dirtyNoteId == saved.id || dirtyNoteId == DRAFT_NOTE_ID) dirtyNoteId = null
                        }
                    }
                }
                reloadNotesAndTags()
            }
            return
        }
        val isDirty = hasUnsavedLocalEdits && dirtyNoteId == active.id
        if (!isDirty && (active.isPrivate || active.title.isBlank())) return
        saveJob?.cancel()
        viewModelScope.launch(Dispatchers.IO) {
            notePersistMutex.withLock {
                runCatching {
                    if (isDirty) {
                        b.updateNote(active.id, active.title, active.body)
                        val latest = _state.value.activeNote
                        if (latest == null || (latest.id == active.id && latest.title == active.title && latest.body == active.body)) {
                            hasUnsavedLocalEdits = false
                            if (dirtyNoteId == active.id) dirtyNoteId = null
                        }
                    }
                    if (!active.isPrivate && active.title.isNotBlank()) {
                        b.renameIfUntitled(active.id)?.let { renamed ->
                            _state.update { st ->
                                if (st.activeNote?.id == renamed.id) {
                                    st.copy(activeNote = st.activeNote.copy(filename = renamed.filename))
                                } else st
                            }
                        }
                    }
                }
            }
            reloadNotesAndTags()
        }
    }

    suspend fun importAttachmentFromUri(context: Context, uri: Uri): Pair<String, String>? {
        val b = bridge ?: return null
        val isPrivate = _state.value.activeNote?.isPrivate ?: _state.value.inVault
        return withContext(Dispatchers.IO) {
            runCatching {
                val maxBytes = 20L * 1024L * 1024L
                val rawName = context.contentResolver.query(
                    uri,
                    arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE),
                    null,
                    null,
                    null,
                )?.use { cursor ->
                    if (cursor.moveToFirst()) {
                        val sizeIdx = cursor.getColumnIndex(OpenableColumns.SIZE)
                        if (sizeIdx >= 0 && !cursor.isNull(sizeIdx) && cursor.getLong(sizeIdx) > maxBytes) {
                            throw IllegalArgumentException("Image exceeds the 20 MiB attachment limit")
                        }
                        val nameIdx = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                        if (nameIdx >= 0) cursor.getString(nameIdx) else null
                    } else null
                }
                val bytes = context.contentResolver.openInputStream(uri)?.use { input ->
                    val out = java.io.ByteArrayOutputStream()
                    val buf = ByteArray(16 * 1024)
                    var total = 0L
                    while (true) {
                        val read = input.read(buf)
                        if (read < 0) break
                        total += read
                        if (total > maxBytes) {
                            throw IllegalArgumentException("Image exceeds the 20 MiB attachment limit")
                        }
                        out.write(buf, 0, read)
                    }
                    out.toByteArray()
                } ?: throw IllegalStateException("Could not open selected image")
                val relPath = b.importAttachmentBytes(bytes, isPrivate)
                val alt = rawName
                    ?.substringBeforeLast('.')
                    ?.trim()
                    ?.ifEmpty { "image" }
                    ?: "image"
                alt to relPath
            }.onSuccess {
                showToast("Image attached")
                scheduleDebouncedAutoSync()
            }.onFailure { err ->
                showToast("Could not attach image: ${err.friendlyMessage()}")
            }.getOrNull()
        }
    }

    suspend fun loadAttachmentBytes(relPath: String): ByteArray? {
        val b = bridge ?: return null
        return withContext(Dispatchers.IO) {
            runCatching { b.readAttachmentBytes(relPath).bytes }.getOrNull()
        }
    }

    fun toggleChecklistItem(index: Int) {
        val b = bridge ?: return
        val note = _state.value.activeNote ?: return
        val session = activeDraftSession
        viewModelScope.launch(Dispatchers.IO) {
            notePersistMutex.withLock {
                val targetId = if (note.id == DRAFT_NOTE_ID) {
                    if (note.title.isBlank() && note.body.isBlank()) return@withLock
                    runCatching {
                        persistDraftLocked(
                            b = b,
                            session = session,
                            title = note.title,
                            body = note.body,
                            tags = note.tags,
                            pinned = note.pinned,
                            private = note.isPrivate,
                        ).id
                    }.getOrElse {
                        showToast("Checklist toggle failed: ${it.friendlyMessage()}")
                        return@withLock
                    }
                } else {
                    note.id
                }
                runCatching { b.toggleChecklistItem(targetId, index.toUInt()) }
                    .onSuccess { updated ->
                        _state.update {
                            it.copy(activeNote = updated, editorRevision = it.editorRevision + 1)
                        }
                        reloadNotesAndTags()
                        scheduleDebouncedAutoSync()
                    }
                    .onFailure { showToast("Checklist toggle failed: ${it.friendlyMessage()}") }
            }
        }
    }

    fun togglePinActive() {
        val b = bridge ?: return
        val note = _state.value.activeNote ?: return
        if (note.done) return
        if (note.id == DRAFT_NOTE_ID) {
            val nextPinned = !note.pinned
            _state.update { st ->
                if (st.activeNote?.id == DRAFT_NOTE_ID) {
                    st.copy(activeNote = st.activeNote.copy(pinned = nextPinned))
                } else st
            }
            showToast(formatNoteToast(note.title, if (nextPinned) "pinned" else "unpinned"))
            return
        }
        viewModelScope.launch(Dispatchers.IO) {
            runCatching { b.togglePin(note.id) }
                .onSuccess { updated ->
                    _state.update { it.copy(activeNote = updated) }
                    reloadNotesAndTags()
                    scheduleDebouncedAutoSync()
                    showToast(formatNoteToast(updated.title, if (updated.pinned) "pinned" else "unpinned"))
                }
        }
    }

    fun toggleDoneActive() {
        val note = _state.value.activeNote ?: return
        changeNote(note.id, if (note.done) FfiNoteAction.UNARCHIVE else FfiNoteAction.ARCHIVE)
    }

    private fun changeNote(id: String, action: FfiNoteAction) {
        val b = bridge ?: return
        val state = _state.value
        val note = state.activeNote?.takeIf { it.id == id }
        if (id == DRAFT_NOTE_ID && (note == null || note.title.isBlank() && note.body.isBlank())) {
            closeEditor()
            return
        }
        val session = activeDraftSession
        locallyClosingNoteId = id
        viewModelScope.launch(Dispatchers.IO) {
            try {
                if (note != null) flushPendingEdits()
                notePersistMutex.withLock {
                    if (note != null && id != DRAFT_NOTE_ID && hasUnsavedLocalEdits) {
                        showToast("Save your changes before continuing")
                        return@withLock
                    }
                    val actualId = if (id == DRAFT_NOTE_ID) materializedDraftIds[session] ?: run {
                        showToast("Couldn’t save draft")
                        return@withLock
                    } else id
                    locallyClosingNoteId = actualId
                    val result = b.applyNoteAction(listOf(actualId), action, note?.isPrivate ?: state.inVault)
                    if (result.count > 0uL) {
                        if (id == DRAFT_NOTE_ID && activeDraftSession == session) {
                            materializedDraftIds.remove(session)
                            activeDraftSession++
                            dirtyNoteId = null
                            hasUnsavedLocalEdits = false
                        }
                        _state.update { cur ->
                            if (cur.activeNote?.id == actualId || (cur.activeNote?.id == id && cur.activeNote === note))
                                cur.copy(activeNote = null, route = ScreenRoute.Notes, dialog = null)
                            else cur.copy(dialog = null)
                        }
                    }
                    finishAction(action, result, note?.title?.takeUnless { state.inVault })
                }
            } catch (e: Exception) {
                showToast("Couldn’t update note: ${e.friendlyMessage()}")
            } finally {
                locallyClosingNoteId = null
            }
        }
    }

    fun addTagToActive(rawTag: String) {
        val cleaned = rawTag.trim().removePrefix("#")
        if (cleaned.isEmpty()) return
        val b = bridge ?: return
        val note = _state.value.activeNote ?: return
        if (note.id == DRAFT_NOTE_ID) {
            val normalized = cleaned.lowercase()
            _state.update { st ->
                val live = st.activeNote
                if (live?.id == DRAFT_NOTE_ID && normalized !in live.tags) {
                    st.copy(activeNote = live.copy(tags = live.tags + normalized))
                } else st
            }
            return
        }
        viewModelScope.launch(Dispatchers.IO) {
            runCatching { b.addTag(note.id, cleaned) }
                .onSuccess { updated ->
                    _state.update { it.copy(activeNote = updated) }
                    reloadNotesAndTags()
                    scheduleDebouncedAutoSync()
                }
                .onFailure { showToast("Could not add tag: ${it.friendlyMessage()}") }
        }
    }

    fun removeTagFromActive(tag: String) {
        val b = bridge ?: return
        val note = _state.value.activeNote ?: return
        if (note.id == DRAFT_NOTE_ID) {
            _state.update { st ->
                val live = st.activeNote
                if (live?.id == DRAFT_NOTE_ID) {
                    st.copy(activeNote = live.copy(tags = live.tags.filterNot { it == tag }))
                } else st
            }
            return
        }
        viewModelScope.launch(Dispatchers.IO) {
            runCatching { b.removeTag(note.id, tag) }
                .onSuccess { updated ->
                    _state.update { it.copy(activeNote = updated) }
                    reloadNotesAndTags()
                    scheduleDebouncedAutoSync()
                }
        }
    }

    fun deleteNote(noteId: String) = changeNote(noteId, FfiNoteAction.TRASH)

    fun copyActiveNote() {
        val note = _state.value.activeNote ?: return
        val cleanText = buildString {
            if (note.title.isNotBlank()) {
                append(note.title.trim())
                if (note.body.isNotBlank()) {
                    append("\n\n")
                }
            }
            append(note.body)
        }
        copyToClipboard(cleanText, "note")
    }

    fun shareActiveNote(context: Context, file: Boolean = false) {
        val note = _state.value.activeNote?.takeUnless { it.isPrivate } ?: return
        viewModelScope.launch {
            runCatching {
                val intent = Intent(Intent.ACTION_SEND)
                if (file) {
                    val uri = withContext(Dispatchers.IO) {
                        val folder = java.io.File(app.cacheDir, "shared").apply { mkdirs() }
                        folder.listFiles()?.filter { it.lastModified() < System.currentTimeMillis() - 86400000L }
                            ?.forEach { it.delete() }
                        val output = java.io.File.createTempFile("note-", ".md", folder)
                        output.writeText(note.portableMarkdown())
                        androidx.core.content.FileProvider.getUriForFile(app, app.packageName + ".files", output, note.exportName())
                    }
                    intent.type = "text/markdown"
                    intent.putExtra(Intent.EXTRA_STREAM, uri)
                    intent.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
                } else {
                    intent.type = "text/plain"
                    val body = note.shareBody()
                    if (note.title.isNotBlank() && body.isNotBlank()) {
                        intent.putExtra(Intent.EXTRA_SUBJECT, note.title.trim())
                    }
                    intent.putExtra(Intent.EXTRA_TEXT, body.ifBlank { note.title })
                }
                context.startActivity(Intent.createChooser(intent, "Share note"))
            }.onFailure { showToast("Couldn't share note") }
        }
    }

    fun saveMarkdown(uri: android.net.Uri, text: String) {
        viewModelScope.launch(Dispatchers.IO) {
            runCatching {
                checkNotNull(app.contentResolver.openOutputStream(uri)).bufferedWriter().use { it.write(text) }
            }.onSuccess { showToast("Note saved") }.onFailure { showToast("Couldn't save note") }
        }
    }

    // -------------------------------------------------------------------------
    // Multi-Select & Bulk Actions
    // -------------------------------------------------------------------------

    fun toggleMultiMode() {
        _state.update { cur ->
            if (cur.multiMode) {
                cur.copy(multiMode = false, bulkSelected = emptySet())
            } else {
                cur.copy(multiMode = true, bulkSelected = emptySet())
            }
        }
    }

    fun toggleBulkSelect(noteId: String) {
        _state.update { cur ->
            val next = cur.bulkSelected.toMutableSet()
            if (!next.add(noteId)) next.remove(noteId)
            cur.copy(multiMode = true, bulkSelected = next)
        }
    }

    fun bulkSelectAll() {
        _state.update { cur ->
            val allIds = cur.notes.map { it.id }.toSet()
            val next = if (cur.bulkSelected.size == allIds.size && allIds.isNotEmpty()) emptySet() else allIds
            cur.copy(bulkSelected = next)
        }
    }

    fun clearMultiSelect() {
        _state.update { it.copy(multiMode = false, bulkSelected = emptySet()) }
    }

    fun bulkTogglePin() {
        val b = bridge ?: return
        val st = _state.value
        if (st.tab == NoteTab.Archive) return
        val selectedIds = st.bulkSelected
        if (selectedIds.isEmpty()) return
        val allPinned = st.notes.filter { it.id in selectedIds }.all { it.pinned }
        val targetPinned = !allPinned
        val singleTitle = if (selectedIds.size == 1) {
            st.notes.find { it.id == selectedIds.first() }?.title
        } else null
        viewModelScope.launch(Dispatchers.IO) {
            selectedIds.forEach { id -> runCatching { b.setPin(id, targetPinned) } }
            _state.update { it.copy(multiMode = false, bulkSelected = emptySet()) }
            reloadNotesAndTags()
            scheduleDebouncedAutoSync()
            val msg = if (selectedIds.size == 1) {
                formatNoteToast(singleTitle, if (targetPinned) "pinned" else "unpinned")
            } else if (targetPinned) {
                "Pinned ${selectedIds.size} notes"
            } else {
                "Unpinned ${selectedIds.size} notes"
            }
            showToast(msg)
        }
    }

    fun bulkToggleDone() {
        val state = _state.value
        applyBatch(state.bulkSelected.toList(),
            if (state.tab == NoteTab.Active) FfiNoteAction.ARCHIVE else FfiNoteAction.UNARCHIVE, state.inVault)
    }

    fun confirmEmptyArchive() {
        val st = _state.value
        if (st.tab == NoteTab.Archive && st.tagFilter == null && st.searchQuery.isEmpty() && st.notes.isNotEmpty()) {
            val ids = st.notes.filterNot { it.hasConflict }.map { it.id }
            if (ids.isEmpty()) {
                showToast("Review the different versions of these notes first")
                return
            }
            openDialog(ActiveDialog.EmptyArchive(ids, st.inVault, st.notes.size - ids.size))
        }
    }

    fun bulkDeleteConfirmed() {
        val st = _state.value
        when (val dialog = st.dialog) {
            is ActiveDialog.EmptyArchive -> if (dialog.private == st.inVault && st.tab == NoteTab.Archive &&
                st.tagFilter == null && st.searchQuery.isEmpty()) {
                applyBatch(dialog.ids, FfiNoteAction.EMPTY_ARCHIVE, dialog.private)
            }
            ActiveDialog.ConfirmBulkDelete -> applyBatch(st.bulkSelected.toList(), FfiNoteAction.TRASH, st.inVault)
            else -> Unit
        }
    }

    private fun applyBatch(ids: List<String>, action: FfiNoteAction, private: Boolean) {
        val b = bridge ?: return
        if (ids.isEmpty()) return
        val title = if (!private && ids.size == 1) _state.value.notes.find { it.id == ids.first() }?.title else null
        _state.update { it.copy(multiMode = false, bulkSelected = emptySet(), dialog = null) }
        viewModelScope.launch(Dispatchers.IO) {
            runCatching { b.applyNoteAction(ids, action, private) }
                .onSuccess { finishAction(action, it, title) }
                .onFailure { showToast("Couldn’t update notes") }
        }
    }

    private suspend fun finishAction(action: FfiNoteAction, result: FfiActionResult, title: String?) {
        val count = result.count.toInt()
        val noun = if (count == 1) "note" else "notes"
        val baseMessage = if (count == 1 && title != null) {
            val verb = when (action) {
                FfiNoteAction.ARCHIVE -> "archived"
                FfiNoteAction.UNARCHIVE -> "unarchived"
                else -> "moved to Trash"
            }
            formatNoteToast(title, verb)
        } else {
            when (action) {
                FfiNoteAction.ARCHIVE -> "Archived $count $noun"
                FfiNoteAction.UNARCHIVE -> "Unarchived $count $noun"
                else -> "Moved $count $noun to Trash"
            }
        }
        val skippedSuffix = if (result.skipped > 0uL) " · ${result.skipped} skipped" else ""
        val message = baseMessage + skippedSuffix

        reloadNotesAndTags()
        scheduleDebouncedAutoSync()
        val undo = if (count == 0) null else NoticeAction("Undo") {
            viewModelScope.launch(Dispatchers.IO) {
                val restored = bridge?.undoNoteAction(result.undo)?.toInt() ?: 0
                reloadNotesAndTags()
                scheduleDebouncedAutoSync()
                val summary = if (restored == count) {
                    "Undone"
                } else {
                    "Restored $restored · ${count - restored} skipped"
                }
                showToast(summary)
            }
        }
        postNotice(Notice(message, undo))
    }

    // -------------------------------------------------------------------------
    // Private Vault (4-Digit PIN + Hardware BiometricPrompt DEK)
    // -------------------------------------------------------------------------

    fun vaultPushDigit(digit: Char) {
        if (!digit.isDigit()) return
        _state.update { cur ->
            if (cur.vaultBusy) return@update cur
            if (cur.vaultSetupConfirming) {
                if (cur.vaultPinConfirm.length >= 4) cur
                else cur.copy(vaultPinConfirm = cur.vaultPinConfirm + digit, vaultError = null)
            } else {
                if (cur.vaultPinDraft.length >= 4) cur
                else cur.copy(vaultPinDraft = cur.vaultPinDraft + digit, vaultError = null)
            }
        }
    }

    fun vaultBackspace() {
        _state.update { cur ->
            if (cur.vaultBusy) return@update cur
            if (cur.vaultSetupConfirming) {
                cur.copy(vaultPinConfirm = cur.vaultPinConfirm.dropLast(1), vaultError = null)
            } else {
                cur.copy(vaultPinDraft = cur.vaultPinDraft.dropLast(1), vaultError = null)
            }
        }
    }

    fun vaultSubmitPin() {
        val b = bridge ?: return
        val st = _state.value
        if (st.vaultBusy) return

        when (st.vaultGateMode) {
            VaultGateMode.ChangePinCurrent -> {
                if (st.vaultPinDraft.length != 4) {
                    _state.update { it.copy(vaultError = "Enter your current 4-digit PIN") }
                    return
                }
                val currentPin = st.vaultPinDraft
                _state.update { it.copy(vaultBusy = true, vaultError = null) }
                viewModelScope.launch {
                    runCatching { b.verifyVaultPin(currentPin) }
                        .onSuccess { ok ->
                            if (ok) {
                                changePinVerifiedCurrent = currentPin
                                _state.update {
                                    it.copy(
                                        vaultBusy = false,
                                        vaultGateMode = VaultGateMode.ChangePinNew,
                                        vaultPinDraft = "",
                                        vaultError = null,
                                    )
                                }
                            } else {
                                _state.update {
                                    it.copy(
                                        vaultBusy = false,
                                        vaultPinDraft = "",
                                        vaultError = "Incorrect PIN",
                                    )
                                }
                            }
                        }
                        .onFailure { err ->
                            _state.update {
                                it.copy(
                                    vaultBusy = false,
                                    vaultPinDraft = "",
                                    vaultError = err.friendlyMessage("Could not verify PIN"),
                                )
                            }
                        }
                }
                return
            }
            VaultGateMode.ChangePinNew -> {
                if (st.vaultPinDraft.length != 4) {
                    _state.update { it.copy(vaultError = "Enter a new 4-digit PIN") }
                    return
                }
                changePinCandidateNew = st.vaultPinDraft
                _state.update {
                    it.copy(
                        vaultGateMode = VaultGateMode.ChangePinConfirm,
                        vaultPinDraft = "",
                        vaultError = null,
                    )
                }
                return
            }
            VaultGateMode.ChangePinConfirm -> {
                if (st.vaultPinDraft.length != 4) {
                    _state.update { it.copy(vaultError = "Re-enter your new 4-digit PIN") }
                    return
                }
                if (st.vaultPinDraft != changePinCandidateNew) {
                    changePinCandidateNew = ""
                    _state.update {
                        it.copy(
                            vaultGateMode = VaultGateMode.ChangePinNew,
                            vaultPinDraft = "",
                            vaultError = "PINs didn't match - try again",
                        )
                    }
                    return
                }
                val oldPin = changePinVerifiedCurrent
                val newPin = st.vaultPinDraft
                _state.update { it.copy(vaultBusy = true, vaultError = null) }
                viewModelScope.launch {
                    runCatching { b.changeVaultPin(oldPin, newPin) }
                        .onSuccess {
                            changePinVerifiedCurrent = ""
                            changePinCandidateNew = ""
                            _state.update { cur ->
                                cur.copy(
                                    vaultBusy = false,
                                    vaultPinDraft = "",
                                    vaultError = null,
                                    vaultGateMode = VaultGateMode.UnlockOrSetup,
                                    route = cur.vaultReturnRoute,
                                )
                            }
                            showToast("PIN updated")
                        }
                        .onFailure { err ->
                            changePinVerifiedCurrent = ""
                            changePinCandidateNew = ""
                            _state.update {
                                it.copy(
                                    vaultBusy = false,
                                    vaultGateMode = VaultGateMode.ChangePinCurrent,
                                    vaultPinDraft = "",
                                    vaultError = err.friendlyMessage("Could not update PIN"),
                                )
                            }
                        }
                }
                return
            }
            VaultGateMode.UnlockOrSetup -> Unit
        }

        if (!st.vaultStatus.initialized) {
            if (!st.vaultSetupConfirming) {
                if (st.vaultPinDraft.length != 4) {
                    _state.update { it.copy(vaultError = "Enter a 4-digit PIN") }
                    return
                }
                _state.update {
                    it.copy(vaultSetupConfirming = true, vaultPinConfirm = "", vaultError = null)
                }
                return
            }
            if (st.vaultPinConfirm != st.vaultPinDraft) {
                _state.update {
                    it.copy(
                        vaultSetupConfirming = false,
                        vaultPinDraft = "",
                        vaultPinConfirm = "",
                        vaultError = "PINs didn't match - try again",
                    )
                }
                return
            }
            val pin = st.vaultPinDraft
            _state.update { it.copy(vaultBusy = true, vaultError = null) }
            viewModelScope.launch {
                runCatching { b.setupVault(pin) }
                    .onSuccess {
                        onVaultUnlockedSuccess()
                        showToast("PIN set")
                    }
                    .onFailure { err ->
                        _state.update {
                            it.copy(
                                vaultBusy = false,
                                vaultPinDraft = "",
                                vaultPinConfirm = "",
                                vaultSetupConfirming = false,
                                vaultError = err.friendlyMessage("Setup failed"),
                            )
                        }
                    }
            }
        } else {
            if (st.vaultPinDraft.length != 4) {
                _state.update { it.copy(vaultError = "Enter your 4-digit PIN") }
                return
            }
            val pin = st.vaultPinDraft
            _state.update { it.copy(vaultBusy = true, vaultError = null) }
            viewModelScope.launch {
                runCatching { b.unlockVault(pin) }
                    .onSuccess {
                        onVaultUnlockedSuccess()
                    }
                    .onFailure {
                        _state.update {
                            it.copy(
                                vaultBusy = false,
                                vaultPinDraft = "",
                                vaultError = "Incorrect PIN",
                            )
                        }
                    }
            }
        }
    }

    private suspend fun onVaultUnlockedSuccess() {
        val b = bridge ?: return
        val vault = withContext(Dispatchers.IO) { runCatching { b.vaultStatus() }.getOrNull() }
        val createAfter = _state.value.createNoteAfterVaultUnlock
        _state.update { cur ->
            cur.switchCollection(true).copy(
                vaultStatus = vault ?: cur.vaultStatus.copy(initialized = true, unlocked = true),
                vaultGateMode = VaultGateMode.UnlockOrSetup,
                vaultBusy = false,
                vaultPinDraft = "",
                vaultPinConfirm = "",
                vaultSetupConfirming = false,
                vaultError = null,
                createNoteAfterVaultUnlock = false,
                route = ScreenRoute.Notes,
            )
        }
        if (createAfter) {
            createNote(private = true, checklist = false)
        } else {
            reloadNotesAndTags()
        }
    }

    fun lockVault() {
        val b = bridge ?: return
        viewModelScope.launch(Dispatchers.IO) {
            flushPendingEdits()
            b.lockVault()
            _state.update { it.afterLock() }
            reloadNotesAndTags()
            showToast("Private notes locked")
        }
    }

    fun toggleBiometricUnlock(activity: FragmentActivity, enable: Boolean) {
        val b = bridge ?: return
        if (!enable) {
            BiometricVaultHelper.deleteWrappingKey()
            viewModelScope.launch {
                app.preferencesStore.clearBiometric()
                showToast("Biometric unlock off")
            }
            return
        }
        if (!_state.value.vaultStatus.unlocked) {
            showToast("Unlock private notes first to turn on biometrics")
            return
        }
        viewModelScope.launch(Dispatchers.IO) {
            val dek = runCatching { b.exportUnlockedDekBytes() }.getOrElse {
                showToast("Unlock private notes first")
                return@launch
            }
            withContext(Dispatchers.Main) {
                BiometricVaultHelper.enrollWithBiometricPrompt(
                    activity = activity,
                    dekBytes = dek,
                    onSuccess = { ct, iv ->
                        viewModelScope.launch {
                            app.preferencesStore.saveWrappedDek(ct, iv)
                            showToast("Biometric unlock on")
                        }
                    },
                    onError = { msg -> showToast(msg) },
                )
            }
        }
    }

    fun triggerBiometricVaultUnlock(activity: FragmentActivity) {
        val b = bridge ?: return
        viewModelScope.launch {
            val wrapped = if (_state.value.androidPrefs.biometricEnabled) app.preferencesStore.loadWrappedDek() else null
            if (wrapped == null) {
                showToast("Unlock with your PIN, then turn on Biometric unlock in Settings.")
                return@launch
            }
            val (ct, iv) = wrapped
            BiometricVaultHelper.unlockWithBiometricPrompt(
                activity = activity,
                ciphertext = ct,
                iv = iv,
                onSuccess = { plainDek ->
                    viewModelScope.launch(Dispatchers.IO) {
                        val res = runCatching { b.unlockVaultWithDekBytes(plainDek) }
                        plainDek.fill(0)
                        res.onSuccess {
                            onVaultUnlockedSuccess()
                        }.onFailure { err ->
                            _state.update { it.copy(vaultError = err.friendlyMessage("Biometric unlock failed")) }
                        }
                    }
                },
                onInvalidated = {
                    viewModelScope.launch {
                        app.preferencesStore.clearBiometric()
                        showToast("Biometrics changed - unlock with PIN to re-enable")
                    }
                },
                onError = { msg -> showToast(msg) },
            )
        }
    }

    // -------------------------------------------------------------------------
    // LAN Wi-Fi Sync & Pairing
    // -------------------------------------------------------------------------

    fun toggleLanSync(enable: Boolean) {
        app.syncPaused = !enable
        val settings = _state.value.settings
        val hasPaired = _state.value.peers.any { it.paired }
        app.schedulePeriodicSync(
            enabled = enable && settings?.autoSyncWifi == true && hasPaired,
            hasRemoteAddresses = settings?.remoteAddresses?.isNotEmpty() == true,
        )
        viewModelScope.launch {
            if (enable) {
                startLanSyncInternal(silent = false)
            } else {
                val b = bridge ?: return@launch
                withContext(Dispatchers.IO) { b.stopLanSync() }
                app.multicastController.release()
                syncVisualUntilMs = 0L
                _state.update { it.copy(syncRunning = false, syncState = FfiSyncState.Idle) }
                showToast("Sync paused")
            }
        }
    }

    private suspend fun startLanSyncInternal(silent: Boolean) {
        val b = bridge ?: return
        app.multicastController.acquire()
        runCatching { withContext(Dispatchers.IO) { app.syncMutex.withLock { b.startLanSync(true) } } }
            .onSuccess {
                _state.update { it.copy(syncRunning = true) }
                reloadSyncAndConflicts()
                if (!silent) showToast("Sync on")
            }
            .onFailure { err ->
                Log.w("AeroNoteSync", "startLanSync failed: ${err.friendlyMessage()}", err)
                app.multicastController.release()
                if (!silent) showToast("Couldn't start sync: ${err.friendlyMessage()}")
            }
    }

    fun openShowPairing() {
        _state.update {
            it.copy(
                dialog = ActiveDialog.ShowPairing,
                pairBusy = false,
                pairError = null,
            )
        }
        regeneratePairingSession()
    }

    fun openPeerInfo(peerId: String) {
        _state.update {
            it.copy(
                dialog = ActiveDialog.PeerInfo(peerId),
                pairError = null,
            )
        }
    }

    fun openScanQr() {
        _state.update {
            it.copy(
                dialog = ActiveDialog.ScanQr,
                pairBusy = false,
                pairError = null,
            )
        }
    }

    fun openPairWithPeer(peerId: String, peerName: String, shortId: String) {
        _state.update {
            it.copy(
                dialog = ActiveDialog.PairWithPeer(
                    peerId = peerId,
                    peerName = peerName,
                    shortId = shortId,
                ),
                pairBusy = false,
                pairError = null,
            )
        }
    }

    fun clearPairError() {
        _state.update { it.copy(pairError = null) }
    }

    fun regeneratePairingSession() {
        val b = bridge ?: return
        viewModelScope.launch {
            app.multicastController.acquire()
            runCatching {
                val (qr, pin) = withContext(Dispatchers.IO) {
                    val qrSession = b.startQrPairing()
                    val pinSession = b.startPinPairing()
                    qrSession to pinSession
                }
                _state.update {
                    it.copy(
                        syncRunning = true,
                        activeQr = qr,
                        activePin = pin,
                        pairingRemainingSecs = minOf(qr.remainingSecs, pin.remainingSecs).toLong(),
                        pairError = null,
                    )
                }
            }.onFailure { err ->
                _state.update { it.copy(pairError = err.friendlyMessage("Failed to start pairing")) }
            }
        }
    }

    fun pairWithQrUri(uri: String) {
        val b = bridge ?: return
        val cleaned = uri.trim()
        if (cleaned.isEmpty()) {
            _state.update { it.copy(pairError = "Scan a QR code or paste a pairing link") }
            return
        }
        Log.i("AeroNoteSync", "pairWithQrUri start")
        _state.update { it.copy(pairBusy = true, pairError = null) }
        viewModelScope.launch {
            app.multicastController.acquire()
            runCatching { withContext(Dispatchers.IO) { b.pairWithQr(cleaned, emptyList()) } }
                .onSuccess { peer ->
                    Log.i("AeroNoteSync", "pairWithQrUri success peer=${peer.name} (${peer.shortId})")
                    _state.update {
                        it.copy(
                            pairBusy = false,
                            pairError = null,
                            dialog = null,
                            activeQr = null,
                            activePin = null,
                            pairingRemainingSecs = 0,
                        )
                    }
                    reloadSyncAndConflicts()
                    val st = _state.value
                    app.schedulePeriodicSync(
                        enabled = st.settings?.autoSyncWifi == true && !app.syncPaused,
                        hasRemoteAddresses = st.settings?.remoteAddresses?.isNotEmpty() == true,
                    )
                    showToast("Paired with ${peer.name}")
                    syncWithPeer(peer.id)
                }
                .onFailure { err ->
                    val msg = err.friendlyMessage("QR pairing failed")
                    Log.w("AeroNoteSync", "pairWithQrUri failed: $msg", err)
                    _state.update {
                        it.copy(pairBusy = false, pairError = msg)
                    }
                    if (_state.value.dialog == null) showToast("Pair failed: $msg")
                }
        }
    }

    fun pairWithPin(peerId: String, pin: String) {
        val b = bridge ?: return
        val normalizedPin = pin.filter { it.isDigit() }
        if (peerId.trim().isEmpty()) {
            _state.update { it.copy(pairError = "Missing target peer") }
            return
        }
        if (normalizedPin.length != 6) {
            _state.update { it.copy(pairError = "Enter the 6-digit pairing PIN") }
            return
        }
        _state.update { it.copy(pairBusy = true, pairError = null) }
        viewModelScope.launch {
            app.multicastController.acquire()
            runCatching { withContext(Dispatchers.IO) { b.pairWithPin(peerId.trim(), normalizedPin, emptyList()) } }
                .onSuccess { peer ->
                    _state.update {
                        it.copy(
                            pairBusy = false,
                            pairError = null,
                            dialog = null,
                            activeQr = null,
                            activePin = null,
                            pairingRemainingSecs = 0,
                        )
                    }
                    reloadSyncAndConflicts()
                    val st = _state.value
                    app.schedulePeriodicSync(
                        enabled = st.settings?.autoSyncWifi == true && !app.syncPaused,
                        hasRemoteAddresses = st.settings?.remoteAddresses?.isNotEmpty() == true,
                    )
                    showToast("Paired with ${peer.name}")
                    syncWithPeer(peer.id)
                }
                .onFailure { err ->
                    _state.update {
                        it.copy(pairBusy = false, pairError = err.friendlyMessage("PIN pairing failed"))
                    }
                }
        }
    }

    fun syncWithPeer(peerId: String) {
        val b = bridge ?: return
        viewModelScope.launch {
            flushPendingEdits()
            app.multicastController.acquire()
            val peerName = _state.value.peers.find { it.id == peerId }?.name
            val startedAt = SystemClock.elapsedRealtime()
            syncVisualUntilMs = startedAt + MIN_SYNC_VISUAL_MS
            _state.update { it.copy(syncState = FfiSyncState.Syncing(peerName = peerName)) }
            val result = runCatching { withContext(Dispatchers.IO) { b.syncWithPeer(peerId, emptyList()) } }
            val minDuration = if (result.isSuccess) MIN_SYNC_VISUAL_MS else 350L
            val remaining = minDuration - (SystemClock.elapsedRealtime() - startedAt)
            if (remaining > 0) delay(remaining)
            syncVisualUntilMs = 0L
            result
                .onSuccess { report ->
                    reloadSyncAndConflicts()
                    reloadNotesAndTags()
                    val total = report.filesPulled.toInt() + report.filesPushed.toInt() +
                        report.cleanMerges.toInt() + report.deletesApplied.toInt()
                    showToast(if (total == 0) "Up to date" else "Synced")
                }
                .onFailure { err ->
                    val msg = err.friendlyMessage("Couldn't sync")
                    Log.w("AeroNoteSync", "syncWithPeer failed: $msg", err)
                    reloadSyncAndConflicts()
                    val toast = if (
                        msg.endsWith("is offline") ||
                        msg.endsWith("is unreachable") ||
                        msg.endsWith("disconnected before sync finished")
                    ) {
                        msg
                    } else {
                        "Couldn't sync: $msg"
                    }
                    showToast(toast)
                }
        }
    }

    fun syncAllPeers() {
        val b = bridge ?: return
        viewModelScope.launch {
            flushPendingEdits()
            app.multicastController.acquire()
            val startedAt = SystemClock.elapsedRealtime()
            syncVisualUntilMs = startedAt + MIN_SYNC_VISUAL_MS
            _state.update { it.copy(syncState = FfiSyncState.Syncing(peerName = null)) }
            val result = runCatching { withContext(Dispatchers.IO) { b.syncAllPairedPeers() } }
            val minDuration = if (result.isSuccess) MIN_SYNC_VISUAL_MS else 350L
            val remaining = minDuration - (SystemClock.elapsedRealtime() - startedAt)
            if (remaining > 0) delay(remaining)
            syncVisualUntilMs = 0L
            result
                .onSuccess { reports ->
                    reloadSyncAndConflicts()
                    reloadNotesAndTags()
                    val total = reports.sumOf {
                        it.filesPulled.toInt() + it.filesPushed.toInt() +
                            it.cleanMerges.toInt() + it.deletesApplied.toInt()
                    }
                    showToast(
                        when {
                            reports.isEmpty() -> "No paired devices yet"
                            total == 0 -> "Everything up to date"
                            else -> "Synced"
                        }
                    )
                }
                .onFailure { err ->
                    val msg = err.friendlyMessage("No paired devices reachable")
                    Log.w("AeroNoteSync", "syncAllPeers failed: $msg", err)
                    reloadSyncAndConflicts()
                    val toast = if (
                        msg.endsWith("is offline") ||
                        msg.endsWith("is unreachable") ||
                        msg.endsWith("disconnected before sync finished")
                    ) {
                        "No paired devices reachable"
                    } else {
                        "Couldn't sync: $msg"
                    }
                    showToast(toast)
                }
        }
    }

    fun unpairPeer(peerId: String) {
        val b = bridge ?: return
        viewModelScope.launch(Dispatchers.IO) {
            runCatching { b.unpairPeer(peerId) }
            reloadSyncAndConflicts()
            val st = _state.value
            val hasPaired = st.peers.any { it.paired }
            app.schedulePeriodicSync(
                enabled = st.settings?.autoSyncWifi == true && hasPaired && !app.syncPaused,
                hasRemoteAddresses = st.settings?.remoteAddresses?.isNotEmpty() == true,
            )
            showToast("Device unpaired")
        }
    }

    fun enterResolveConflict() {
        val b = bridge ?: return
        val noteId = _state.value.activeNote?.id ?: return
        if (noteId == DRAFT_NOTE_ID) return
        viewModelScope.launch(Dispatchers.IO) {
            flushPendingEdits()
            if (hasUnsavedLocalEdits || _state.value.activeNote?.id != noteId) return@launch
            runCatching { b.inlineConflictView(noteId) }
                .onSuccess { view ->
                    val defaults = view.segments.mapNotNull { seg ->
                        when (seg) {
                            is FfiInlineConflictSegment.Conflict -> seg.variants.map { it.defaultSelected }
                            is FfiInlineConflictSegment.Unchanged -> null
                        }
                    }
                    if (defaults.isEmpty()) {
                        reloadNotesAndTags()
                        showToast("Already resolved")
                        return@launch
                    }
                    _state.update { cur ->
                        if (cur.activeNote?.id != noteId || cur.route != ScreenRoute.Editor || cur.inlineConflict != null) return@update cur
                        val ret = if (cur.editorMode == EditorMode.ResolveConflict) {
                            EditorMode.Preview
                        } else {
                            cur.editorMode
                        }
                        cur.copy(
                            inlineConflict = InlineConflictUiState(
                                view = view,
                                selections = defaults,
                                returnMode = ret,
                            ),
                            editorMode = EditorMode.ResolveConflict,
                            dialog = null,
                        )
                    }
                    refreshReview()
                }
                .onFailure { showToast("Unable to compare conflict: ${it.friendlyMessage()}") }
        }
    }

    fun toggleInlineConflictVariant(groupIndex: Int, variantIndex: Int) {
        _state.update { cur ->
            val inline = cur.inlineConflict ?: return@update cur
            if (inline.saving) return@update cur
            val updated = inline.selections.mapIndexed { gIdx, group ->
                if (gIdx != groupIndex) group
                else group.mapIndexed { vIdx, checked -> if (vIdx == variantIndex) !checked else checked }
            }
            cur.copy(inlineConflict = inline.copy(selections = updated))
        }
    }

    fun cancelResolveConflict() {
        _state.update { cur ->
            if (cur.inlineConflict?.saving == true) return@update cur
            val targetMode = cur.inlineConflict?.returnMode ?: EditorMode.Preview
            cur.copy(
                inlineConflict = null,
                editorMode = if (cur.editorMode == EditorMode.ResolveConflict) targetMode else cur.editorMode,
            )
        }
    }

    fun saveResolveConflict() {
        val b = bridge ?: return
        val state = _state.value
        val inline = state.inlineConflict ?: return
        if (inline.saving || !_state.compareAndSet(state, state.copy(inlineConflict = inline.copy(saving = true)))) return
        viewModelScope.launch(Dispatchers.IO) {
            val merged = assembleInlineConflict(inline.view, inline.selections)
            runCatching { b.resolveNoteConflicts(inline.view.noteId, inline.view.revision, merged) }
                .onSuccess { updated ->
                    _state.update {
                        if (it.inlineConflict?.view !== inline.view) return@update it
                        it.copy(
                            activeNote = updated,
                            editorRevision = it.editorRevision + 1,
                            inlineConflict = null,
                            editorMode = inline.returnMode,
                        )
                    }
                    reloadSyncAndConflicts()
                    reloadNotesAndTags()
                    scheduleDebouncedAutoSync()
                    showToast("Conflict resolved")
                }
                .onFailure { error ->
                    _state.update { cur ->
                        if (cur.inlineConflict?.view === inline.view) cur.copy(inlineConflict = inline) else cur
                    }
                    refreshReview()
                    if (_state.value.inlineConflict?.view === inline.view) showToast("Resolve failed: ${error.friendlyMessage()}")
                }
        }
    }

    private fun scheduleDebouncedAutoSync() {
        // Live transfers are coordinated by Rust. WorkManager covers process suspension.
        val settings = _state.value.settings
        if (!app.syncPaused && settings?.autoSyncWifi == true && _state.value.peers.any { it.paired }) {
            app.aeronoteSyncLater(hasRemoteAddresses = settings.remoteAddresses.isNotEmpty())
        }
    }

    private fun changePreferences(change: (AeroNoteBridge) -> Unit) {
        val b = bridge ?: return
        viewModelScope.launch(Dispatchers.IO) {
            runCatching {
                change(b)
                val preferences = b.getSettings()
                val items = b.listTrash()
                _state.update { cur ->
                    cur.copy(settings = preferences, trash = items.filter { !it.`private` || cur.vaultStatus.unlocked })
                }
                val hasPaired = _state.value.peers.any { it.paired }
                app.schedulePeriodicSync(
                    enabled = preferences.autoSyncWifi && hasPaired && !app.syncPaused,
                    hasRemoteAddresses = preferences.remoteAddresses.isNotEmpty(),
                )
            }.onFailure { showToast(it.friendlyMessage()) }
        }
    }

    fun setPreviewDefault(value: Boolean) = changePreferences { it.setPreviewOnOpen(value) }
    fun setRemote(id: String, route: String) = changePreferences { it.setRemoteAddress(id, route) }
    fun setRetention(value: UInt) = changePreferences { it.setTrashDays(value) }
    fun setAttachmentCleanupDays(value: UInt) = changePreferences { it.setAttachmentCleanupDays(value) }
    fun refreshTrash() = changePreferences { }
    fun restoreTrash(key: String) {
        val title = _state.value.trash.find { it.key == key }?.title
        changePreferences {
            it.restoreTrash(key)
            showToast(formatNoteToast(title, "restored"))
        }
    }
    fun purgeTrash(keys: List<String>) = changePreferences { b -> keys.forEach { b.purgeTrash(it) } }

    // -------------------------------------------------------------------------
    // Settings & Dialogs
    // -------------------------------------------------------------------------

    fun setDarkMode(dark: Boolean) {
        val b = bridge ?: return
        viewModelScope.launch(Dispatchers.IO) {
            runCatching { b.setDarkMode(dark) }
                .onSuccess { updated -> _state.update { it.copy(settings = updated) } }
        }
    }

    fun setAutomaticChecks(enabled: Boolean) {
        viewModelScope.launch { app.preferencesStore.setCheckForUpdates(enabled) }
    }

    private fun checkIfDue() {
        if (isForeground && _state.value.androidPrefs.checkForUpdates &&
            SystemClock.elapsedRealtime() >= nextUpdateCheck && !_state.value.appUpdate.available
        ) checkForUpdates()
    }

    fun checkForUpdates() {
        val status = _state.value.appUpdate
        if (status == AppUpdate.Checking || status == AppUpdate.Downloading) return
        nextUpdateCheck = SystemClock.elapsedRealtime() + TimeUnit.DAYS.toMillis(1)
        _state.update { it.copy(appUpdate = AppUpdate.Checking) }
        viewModelScope.launch {
            val result = withContext(Dispatchers.IO) {
                try {
                    val release = checkAndroidUpdate(BuildConfig.VERSION_NAME)
                    when {
                        release == null -> AppUpdate.Current
                        !canInstallUpdate() -> AppUpdate.Unsupported
                        else -> AppUpdate.Available(release)
                    }
                } catch (_: FfiException) {
                    AppUpdate.Failed("Couldn’t reach GitHub to check for updates.")
                }
            }
            _state.update { it.copy(appUpdate = result) }
            if (result.available && _state.value.route != ScreenRoute.Settings) {
                showToast("Update available in Settings")
            }
        }
    }

    fun downloadAndroidUpdate() {
        val status = _state.value.appUpdate as? AppUpdate.Available ?: return
        _state.update { it.copy(appUpdate = AppUpdate.Downloading) }
        viewModelScope.launch {
            val result = withContext(Dispatchers.IO) {
                try {
                    AppUpdate.Ready(downloadUpdate(app, status.release))
                } catch (_: Exception) {
                    AppUpdate.Failed("Couldn’t download or verify the update.")
                }
            }
            _state.update { it.copy(appUpdate = result) }
        }
    }

    fun setDynamicColor(enabled: Boolean) {
        viewModelScope.launch {
            app.preferencesStore.setDynamicColor(enabled)
        }
    }

    fun setAutoLockMinutes(minutes: Int) {
        val b = bridge ?: return
        viewModelScope.launch(Dispatchers.IO) {
            runCatching { b.setAutoLockMinutes(minutes.toUInt()) }
                .onSuccess { updated ->
                    val vault = runCatching { b.vaultStatus() }.getOrNull()
                    _state.update {
                        it.copy(
                            settings = updated,
                            vaultStatus = vault ?: it.vaultStatus,
                            dialog = null,
                        )
                    }
                    showToast("Auto-lock set to $minutes min")
                }
        }
    }

    fun setAutoSyncWifi(enabled: Boolean) {
        val b = bridge ?: return
        viewModelScope.launch(Dispatchers.IO) {
            runCatching { b.setAutoSyncWifi(enabled) }
                .onSuccess { updated ->
                    _state.update { it.copy(settings = updated) }
                    if (enabled) app.syncPaused = false
                    val hasPaired = _state.value.peers.any { it.paired }
                    app.schedulePeriodicSync(
                        enabled = enabled && hasPaired,
                        hasRemoteAddresses = updated.remoteAddresses.isNotEmpty(),
                    )
                    if (enabled) startLanSyncInternal(silent = true)
                }
        }
    }

    fun setDeviceName(name: String) {
        val b = bridge ?: return
        val trimmed = name.trim()
        if (trimmed.isEmpty()) return
        viewModelScope.launch(Dispatchers.IO) {
            runCatching { b.setDeviceName(trimmed) }
                .onSuccess { updated ->
                    val settings = runCatching { b.getSettings() }.getOrNull()
                    _state.update {
                        it.copy(
                            localDevice = updated,
                            settings = settings ?: it.settings,
                            dialog = null,
                        )
                    }
                    showToast("Device renamed to ${updated.deviceName}")
                }
        }
    }

    fun rebuildIndex() {
        val b = bridge ?: return
        viewModelScope.launch(Dispatchers.IO) {
            runCatching { b.rebuildIndex() }
                .onSuccess { count ->
                    reloadNotesAndTags()
                    showToast("Search index updated ($count notes)")
                }
                .onFailure { showToast("Couldn't refresh search: ${it.friendlyMessage()}") }
        }
    }

    fun openDialog(dialog: ActiveDialog) {
        if (dialog is ActiveDialog.ConfirmDelete && dialog.noteId == DRAFT_NOTE_ID) {
            deleteNote(DRAFT_NOTE_ID)
            return
        }
        _state.update { it.copy(dialog = dialog, pairError = null) }
    }

    fun closeDialog() {
        val wasHosting = _state.value.dialog is ActiveDialog.ShowPairing
        if (wasHosting) {
            bridge?.cancelPairing()
        }
        _state.update {
            it.copy(
                dialog = null,
                pairBusy = false,
                pairError = null,
                activeQr = if (wasHosting) null else it.activeQr,
                activePin = if (wasHosting) null else it.activePin,
                pairingRemainingSecs = if (wasHosting) 0 else it.pairingRemainingSecs,
            )
        }
    }

    fun copyToClipboard(text: String, label: String) {
        val mgr = app.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager
        mgr?.setPrimaryClip(ClipData.newPlainText(label, text))
        showToast("Copied to clipboard")
    }

    fun showToast(message: String) = postNotice(Notice(message))

    private fun postNotice(notice: Notice) {
        viewModelScope.launch {
            if (_state.value.notice?.action != null && notice.action == null) return@launch
            toastJob?.cancel()
            _state.update { it.copy(notice = notice) }
            toastJob = launch {
                delay(if (notice.action == null) 2_600L else 8_000L)
                _state.update { if (it.notice === notice) it.copy(notice = null) else it }
            }
        }
    }

    fun performNoticeAction(notice: Notice) {
        if (_state.value.notice !== notice) return
        toastJob?.cancel()
        _state.update { it.copy(notice = null) }
        notice.action?.perform()
    }

    private companion object {
        const val DRAFT_NOTE_ID = "__aeronote_draft__"
        const val MIN_SYNC_VISUAL_MS = 1_200L
    }
}

private fun countWords(title: String, body: String): UInt {
    fun countIn(text: String): Int {
        var count = 0
        var inWord = false
        for (ch in text) {
            if (ch.isWhitespace()) {
                inWord = false
            } else if (!inWord) {
                count++
                inWord = true
            }
        }
        return count
    }
    return (countIn(title) + countIn(body)).toUInt()
}

fun formatRelativeTime(epochMs: Long): String {
    val diffSec = ((System.currentTimeMillis() - epochMs) / 1000L).coerceAtLeast(0L)
    return when {
        diffSec < 60 -> "Just now"
        diffSec < 3600 -> "${diffSec / 60}m ago"
        diffSec < 86_400 -> "${diffSec / 3600}h ago"
        diffSec < 86_400 * 7 -> "${diffSec / 86_400}d ago"
        else -> "${TimeUnit.SECONDS.toDays(diffSec) / 7}w ago"
    }
}

fun formatCountdown(totalSecs: Long): String {
    val s = totalSecs.coerceAtLeast(0L)
    return "%d:%02d".format(s / 60, s % 60)
}

fun formatNoteToast(
    title: String?,
    action: String,
    maxTitleChars: Int = 32,
): String {
    val cleaned = title.orEmpty().trim().replace(Regex("\\s+"), " ")
    if (cleaned.isEmpty()) return "Note $action"
    val cpCount = cleaned.codePointCount(0, cleaned.length)
    val display = if (cpCount > maxTitleChars) {
        val endIdx = cleaned.offsetByCodePoints(0, (maxTitleChars - 1).coerceAtLeast(1))
        cleaned.substring(0, endIdx).trimEnd() + "…"
    } else {
        cleaned
    }
    return "\"$display\" $action"
}

private fun canonicalBodyEquals(a: String, b: String): Boolean {
    val normA = if (a.isEmpty()) "" else a.removeSuffix("\n")
    val normB = if (b.isEmpty()) "" else b.removeSuffix("\n")
    return normA == normB
}

private fun Throwable.friendlyMessage(fallback: String = "Unexpected error"): String = when (this) {
    is FfiException.NoteNotFound -> reason.ifBlank { "Note not found" }
    is FfiException.VaultLocked -> "Private notes are locked"
    is FfiException.VaultNotInitialized -> "Set a PIN first"
    is FfiException.InvalidCredentials -> reason.ifBlank { "Incorrect PIN" }
    is FfiException.InvalidInput -> reason.ifBlank { "Invalid input" }
    is FfiException.SyncFailed -> reason.ifBlank { "Couldn't sync" }
    is FfiException.StorageFailed -> reason.ifBlank { "Storage error" }
    is FfiException.Internal -> reason.ifBlank { fallback }
    else -> message?.takeIf { it.isNotBlank() } ?: fallback
}

fun FfiNote.exportName() = title.trim().replace(Regex("""[\\/:*?"<>|\p{Cntrl}]"""), "_")
    .take(64).ifBlank { "Note" } + ".md"

private fun FfiNote.hasHeading() = title.isNotBlank() && body.lineSequence().first().trim() == "# ${title.trim()}"

fun FfiNote.shareBody() = if (hasHeading()) body.substringAfter('\n', "").trimStart('\n') else body

fun FfiNote.portableMarkdown() = if (title.isBlank() || hasHeading()) body else "# ${title.trim()}\n\n$body"
