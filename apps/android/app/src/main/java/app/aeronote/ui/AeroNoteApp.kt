package app.aeronote.ui

import android.view.WindowManager
import androidx.activity.compose.BackHandler
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInHorizontally
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutHorizontally
import androidx.compose.animation.slideOutVertically
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.navigationBarsIgnoringVisibility
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.fragment.app.FragmentActivity
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import app.aeronote.ffi.FfiNote
import app.aeronote.ui.components.rememberOrbitHaptics
import app.aeronote.ui.screens.LanSyncScreen
import app.aeronote.ui.screens.AeroNoteDialogs
import app.aeronote.ui.screens.NoteEditorScreen
import app.aeronote.ui.screens.NotesHomeScreen
import app.aeronote.ui.screens.SettingsScreen
import app.aeronote.ui.screens.VaultGateScreen
import app.aeronote.ui.state.exportName
import app.aeronote.ui.state.portableMarkdown
import app.aeronote.ui.state.ActiveDialog
import app.aeronote.ui.state.AeroNoteViewModel
import app.aeronote.ui.state.ScreenRoute
import app.aeronote.ui.state.NoteTab
import app.aeronote.ui.theme.AeroNoteTheme

val LocalSelectionToolbarVisible = compositionLocalOf { false }

private data class ListPositionKey(
    val inVault: Boolean,
    val tab: NoteTab,
    val searchQuery: String,
    val tagFilter: String?,
)

@Composable
fun AeroNoteApp(
    viewModel: AeroNoteViewModel,
    activity: FragmentActivity,
    selectionToolbarVisible: Boolean = false,
) {
    val state by viewModel.state.collectAsStateWithLifecycle()
    val context = LocalContext.current
    val haptics = rememberOrbitHaptics()
    var wasUnlocked by remember { mutableStateOf(state.vaultStatus.unlocked) }
    LaunchedEffect(state.vaultStatus.unlocked) {
        if (state.vaultStatus.unlocked && !wasUnlocked) {
            haptics.confirm()
        }
        wasUnlocked = state.vaultStatus.unlocked
    }
    val exportSnapshot = remember { androidx.compose.runtime.mutableStateOf<String?>(null) }
    val saveFile = androidx.activity.compose.rememberLauncherForActivityResult(
        androidx.activity.result.contract.ActivityResultContracts.CreateDocument("text/markdown")
    ) { uri ->
        if (uri != null) exportSnapshot.value?.let { viewModel.saveMarkdown(uri, it) }
        exportSnapshot.value = null
    }

    // Block screen capture / scrcpy / recents thumbnails whenever private notes or PIN gate are visible
    val isPrivateVisible = state.inVault || state.trash.any { it.`private` } ||
        state.route == ScreenRoute.VaultGate ||
        (state.route == ScreenRoute.Editor && state.activeNote?.isPrivate == true)
    DisposableEffect(activity, isPrivateVisible) {
        if (isPrivateVisible) {
            activity.window.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
        } else {
            activity.window.clearFlags(WindowManager.LayoutParams.FLAG_SECURE)
        }
        onDispose {
            activity.window.clearFlags(WindowManager.LayoutParams.FLAG_SECURE)
        }
    }

    AeroNoteTheme(
        darkTheme = state.isDark,
        dynamicColor = state.androidPrefs.dynamicColor,
    ) {
        val colors = MaterialTheme.colorScheme

        // Intercept Android system back button / predictive gesture
        val canHandleBack = state.dialog != null ||
            state.multiMode ||
            state.route != ScreenRoute.Notes ||
            state.tab == NoteTab.Archive ||
            state.searchQuery.isNotEmpty() ||
            state.tagFilter != null ||
            state.inVault
        BackHandler(enabled = canHandleBack) {
            viewModel.onBackPressed()
        }

        CompositionLocalProvider(
            LocalSelectionToolbarVisible provides selectionToolbarVisible,
        ) {
            Box(
                modifier = Modifier
                    .fillMaxSize()
                    .background(colors.surface),
            ) {
            if (!state.loading) {
                // Retain scroll positions per tab/filter while switching views or opening a note.
                // Keyed on vault unlock so locking the vault discards private scroll positions.
                val listPositions = remember(state.vaultStatus.unlocked) {
                    object : LinkedHashMap<ListPositionKey, LazyListState>(16, 0.75f, true) {
                        override fun removeEldestEntry(
                            eldest: MutableMap.MutableEntry<ListPositionKey, LazyListState>,
                        ) = size > 16
                    }
                }
                val positionKey = ListPositionKey(
                    inVault = state.inVault,
                    tab = state.tab,
                    searchQuery = state.searchQuery,
                    tagFilter = state.tagFilter,
                )
                val notesListState = listPositions.getOrPut(positionKey) { LazyListState() }
                AnimatedContent(
                    targetState = state.route,
                    transitionSpec = {
                        val direction = if (targetState == ScreenRoute.Notes) -1 else 1
                        val enter = fadeIn(tween(190, delayMillis = 45)) +
                            slideInHorizontally(tween(260, easing = FastOutSlowInEasing)) { direction * it / 12 }
                        val exit = fadeOut(tween(115)) +
                            slideOutHorizontally(tween(180)) { -direction * it / 20 }
                        enter togetherWith exit
                    },
                    label = "rootRoute",
                ) { route ->
                    when (route) {
                        ScreenRoute.Notes -> NotesHomeScreen(
                            state = state,
                            listState = notesListState,
                            onNavigate = { haptics.tick(); viewModel.navigateTo(it) },
                            onOpenVault = { haptics.tick(); viewModel.openVault(false) },
                            onExitVault = { haptics.tick(); viewModel.exitVaultToPublic() },
                            onLockVault = { haptics.confirm(); viewModel.lockVault() },
                            onSearchChange = viewModel::setSearchQuery,
                            onSelectTab = { haptics.tick(); viewModel.setTab(it) },
                            onOpenTagFilter = { haptics.tick(); viewModel.openDialog(ActiveDialog.TagFilterSheet) },
                            onClearFilters = { haptics.tick(); viewModel.clearFilters() },
                            onToggleMulti = { haptics.tick(); viewModel.toggleMultiMode() },
                            onSelectAll = { haptics.tick(); viewModel.bulkSelectAll() },
                            onBulkPin = { haptics.tick(); viewModel.bulkTogglePin() },
                            onBulkDone = { haptics.tick(); viewModel.bulkToggleDone() },
                            onBulkDelete = { haptics.tick(); viewModel.openDialog(ActiveDialog.ConfirmBulkDelete) },
                            onOpenNote = { haptics.tick(); viewModel.openNote(it) },
                            onToggleBulkNote = { if (state.multiMode) haptics.tick(); viewModel.toggleBulkSelect(it) },
                            onCreateNote = { haptics.tick(); viewModel.createNote(state.inVault, false) },
                            onEmptyArchive = { haptics.tick(); viewModel.confirmEmptyArchive() },
                        )

                        ScreenRoute.Editor -> {
                            // Retain the outgoing note snapshot while the editor fades out so
                            // closing never blanks the screen during the exit transition.
                            var exitingNote by remember { mutableStateOf<FfiNote?>(null) }
                            val current = state.activeNote
                            if (current != null) {
                                exitingNote = current
                            } else if (exitingNote?.isPrivate == true && !state.vaultStatus.unlocked) {
                                exitingNote = null
                            }
                            val editorState = if (current != null) state
                            else exitingNote?.let { state.copy(activeNote = it) } ?: state
                            NoteEditorScreen(
                                state = editorState,
                                onBack = { haptics.tick(); viewModel.onBackPressed() },
                                onSetMode = { haptics.tick(); viewModel.setEditorMode(it) },
                                onEdit = viewModel::onNoteEdited,
                                onToggleChecklist = { haptics.tick(); viewModel.toggleChecklistItem(it) },
                                onTogglePin = { haptics.tick(); viewModel.togglePinActive() },
                                onToggleDone = { haptics.confirm(); viewModel.toggleDoneActive() },
                                onAddTagClick = { haptics.tick(); viewModel.openDialog(ActiveDialog.AddTag) },
                                onRemoveTag = { haptics.tick(); viewModel.removeTagFromActive(it) },
                                onCopyNote = { haptics.confirm(); viewModel.copyActiveNote() },
                                onCopyCode = { code -> haptics.confirm(); viewModel.copyToClipboard(code, "code") },
                                onShareNote = { haptics.tick(); viewModel.shareActiveNote(context, it) },
                                onSaveNote = {
                                    haptics.tick()
                                    state.activeNote?.takeUnless { it.isPrivate }?.let {
                                        exportSnapshot.value = it.portableMarkdown()
                                        saveFile.launch(it.exportName())
                                    }
                                },
                                onDeleteNote = {
                                    haptics.tick()
                                    state.activeNote?.id?.let { id ->
                                        viewModel.openDialog(ActiveDialog.ConfirmDelete(id))
                                    }
                                },
                                onEnterResolveConflict = { haptics.tick(); viewModel.enterResolveConflict() },
                                onToggleConflictVariant = viewModel::toggleInlineConflictVariant,
                                onCancelResolveConflict = { haptics.tick(); viewModel.cancelResolveConflict() },
                                onSaveResolveConflict = { haptics.confirm(); viewModel.saveResolveConflict() },
                                onImportImage = { uri ->
                                    haptics.confirm()
                                    viewModel.importAttachmentFromUri(context, uri)
                                },
                                onLoadAttachmentBytes = { relPath ->
                                    viewModel.loadAttachmentBytes(relPath)
                                },
                            )
                        }

                        ScreenRoute.VaultGate -> VaultGateScreen(
                            state = state,
                            onBack = { haptics.tick(); viewModel.onBackPressed() },
                            onPushDigit = viewModel::vaultPushDigit,
                            onBackspace = viewModel::vaultBackspace,
                            onSubmit = { haptics.tick(); viewModel.vaultSubmitPin() },
                            onBiometricUnlock = { viewModel.triggerBiometricVaultUnlock(activity) },
                        )

                        ScreenRoute.Sync -> LanSyncScreen(
                            state = state,
                            onBack = { haptics.tick(); viewModel.navigateTo(ScreenRoute.Notes) },
                            onToggleLanSync = { haptics.toggle(it); viewModel.toggleLanSync(it) },
                            onCopyPeerId = { id -> haptics.confirm(); viewModel.copyToClipboard(id, "Device ID") },
                            onOpenShowPairing = { haptics.tick(); viewModel.openShowPairing() },
                            onOpenScanQr = { haptics.tick(); viewModel.openScanQr() },
                            onOpenPairWithPeer = { id, name, shortId ->
                                haptics.tick()
                                viewModel.openPairWithPeer(id, name, shortId)
                            },
                            onOpenPeerInfo = { haptics.tick(); viewModel.openPeerInfo(it) },
                            onSyncAll = { haptics.tick(); viewModel.syncAllPeers() },
                            onSyncPeer = { haptics.tick(); viewModel.syncWithPeer(it) },
                            onUnpairPeer = { haptics.confirm(); viewModel.unpairPeer(it) },
                        )

                        ScreenRoute.Settings -> SettingsScreen(
                            state = state,
                            onBack = { haptics.tick(); viewModel.navigateTo(ScreenRoute.Notes) },
                            onToggleDynamicColor = { haptics.toggle(it); viewModel.setDynamicColor(it) },
                            onToggleDarkMode = { haptics.toggle(it); viewModel.setDarkMode(it) },
                            onRebuildIndex = { haptics.confirm(); viewModel.rebuildIndex() },
                            onOpenChangePin = { haptics.tick(); viewModel.openChangePin() },
                            onOpenVaultSetup = { haptics.tick(); viewModel.openVault(false) },
                            onToggleBiometric = { enable -> haptics.toggle(enable); viewModel.toggleBiometricUnlock(activity, enable) },
                            onOpenAutoLockPicker = { haptics.tick(); viewModel.openDialog(ActiveDialog.AutoLockPicker) },
                            onOpenEditDeviceName = { haptics.tick(); viewModel.openDialog(ActiveDialog.EditDeviceName) },
                            onToggleAutoSync = { haptics.toggle(it); viewModel.setAutoSyncWifi(it) },
                            preferences = viewModel,
                        )
                    }
                }
            }


            // Modals, Bottom Sheets & Pickers
            AeroNoteDialogs(
                state = state,
                onDismiss = viewModel::closeDialog,
                onSelectTagFilter = { haptics.tick(); viewModel.setTagFilter(it) },
                onAddTag = { haptics.tick(); viewModel.addTagToActive(it) },
                onRemoveTag = { haptics.tick(); viewModel.removeTagFromActive(it) },
                onConfirmDelete = { haptics.confirm(); viewModel.deleteNote(it) },
                onConfirmBulkDelete = { haptics.confirm(); viewModel.bulkDeleteConfirmed() },
                onRegeneratePair = { haptics.tick(); viewModel.regeneratePairingSession() },
                onPairQr = { haptics.confirm(); viewModel.pairWithQrUri(it) },
                onPairPin = { id, pin -> haptics.confirm(); viewModel.pairWithPin(id, pin) },
                onUnpairPeer = { haptics.confirm(); viewModel.unpairPeer(it) },
                onClearPairError = viewModel::clearPairError,
                onCopyText = { text, label -> haptics.confirm(); viewModel.copyToClipboard(text, label) },
                onSaveDeviceName = { haptics.confirm(); viewModel.setDeviceName(it) },
                onSelectAutoLock = { haptics.tick(); viewModel.setAutoLockMinutes(it) },
            )

            // Keep the outgoing message and its measured width until the fade finishes.
            AnimatedContent(
                targetState = state.notice,
                label = "toast",
                contentAlignment = Alignment.BottomCenter,
                transitionSpec = {
                    ((fadeIn() + slideInVertically { it / 2 }) togetherWith
                        (fadeOut() + slideOutVertically { it / 2 })).using(null)
                },
                modifier = Modifier
                    .align(Alignment.BottomCenter)
                    .windowInsetsPadding(WindowInsets.navigationBarsIgnoringVisibility)
                    .padding(bottom = 92.dp, start = 20.dp, end = 20.dp),
            ) { notice ->
                if (notice != null) {
                    Surface(
                        shape = RoundedCornerShape(22.dp),
                        color = colors.inverseSurface,
                        contentColor = colors.inverseOnSurface,
                        shadowElevation = 6.dp,
                    ) {
                        Row(
                            modifier = Modifier.padding(
                                start = 16.dp,
                                end = if (notice.action == null) 16.dp else 6.dp,
                            ),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Text(
                                text = notice.message,
                                style = MaterialTheme.typography.bodyMedium,
                                fontWeight = FontWeight.Medium,
                                maxLines = 3,
                                overflow = TextOverflow.Ellipsis,
                                modifier = Modifier
                                    .weight(1f, fill = false)
                                    .padding(vertical = 13.dp),
                            )
                            notice.action?.let { action ->
                                TextButton(
                                    onClick = {
                                        haptics.tick()
                                        viewModel.performNoticeAction(notice)
                                    },
                                    colors = ButtonDefaults.textButtonColors(
                                        containerColor = colors.inversePrimary,
                                        contentColor = colors.onPrimaryContainer,
                                    ),
                                ) {
                                    Text(action.label, fontWeight = FontWeight.Bold)
                                }
                            }
                        }
                    }
                }
            }
            }
        }
    }
}
