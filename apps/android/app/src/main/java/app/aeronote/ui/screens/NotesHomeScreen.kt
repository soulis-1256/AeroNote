package app.aeronote.ui.screens

import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateDpAsState
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.animation.expandHorizontally
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.scaleIn
import androidx.compose.animation.scaleOut
import androidx.compose.animation.shrinkHorizontally
import androidx.compose.animation.slideInHorizontally
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutHorizontally
import androidx.compose.animation.slideOutVertically
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsPressedAsState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsIgnoringVisibility
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsIgnoringVisibility
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Lock
import androidx.compose.material.icons.outlined.Settings
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.Search
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.lerp
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import app.aeronote.R
import app.aeronote.ffi.FfiNoteSummary
import app.aeronote.ffi.FfiSyncState
import app.aeronote.ui.components.OrbitMark
import app.aeronote.ui.components.rememberOrbitHaptics
import app.aeronote.ui.icons.Archive
import app.aeronote.ui.icons.CheckBox
import app.aeronote.ui.icons.DeleteOutline
import app.aeronote.ui.icons.Description
import app.aeronote.ui.icons.LockOpen
import app.aeronote.ui.icons.PushPin
import app.aeronote.ui.icons.Schedule
import app.aeronote.ui.icons.SelectAll
import app.aeronote.ui.icons.Sync
import app.aeronote.ui.icons.Tag
import app.aeronote.ui.icons.Unarchive
import app.aeronote.ui.state.AeroNoteUiState
import app.aeronote.ui.state.NoteTab
import app.aeronote.ui.state.ScreenRoute
import app.aeronote.ui.state.formatCountdown
import app.aeronote.ui.state.formatRelativeTime
import app.aeronote.ui.theme.DmMonoFamily
import app.aeronote.ui.theme.LocalOrbitColors

@Composable
fun NotesHomeScreen(
    state: AeroNoteUiState,
    listState: LazyListState,
    onNavigate: (ScreenRoute) -> Unit,
    onOpenVault: () -> Unit,
    onExitVault: () -> Unit,
    onLockVault: () -> Unit,
    onSearchChange: (String) -> Unit,
    onSelectTab: (NoteTab) -> Unit,
    onOpenTagFilter: () -> Unit,
    onClearFilters: () -> Unit,
    onToggleMulti: () -> Unit,
    onSelectAll: () -> Unit,
    onBulkPin: () -> Unit,
    onBulkDone: () -> Unit,
    onBulkDelete: () -> Unit,
    onOpenNote: (String) -> Unit,
    onToggleBulkNote: (String) -> Unit,
    onCreateNote: () -> Unit,
    onEmptyArchive: () -> Unit,
) {
    val colors = MaterialTheme.colorScheme
    val orbit = LocalOrbitColors.current
    val pinned = if (state.tab == NoteTab.Archive) emptyList() else state.notes.filter { it.pinned }
    val others = if (state.tab == NoteTab.Archive) state.notes else state.notes.filterNot { it.pinned }
    val topStripBg by animateColorAsState(
        targetValue = if (state.inVault) orbit.vaultStrip else colors.surface,
        animationSpec = tween(220),
        label = "homeTopStripBg",
    )

    val hasFilter = state.searchQuery.isNotEmpty() || state.tagFilter != null
    val empty = state.notes.isEmpty() && !hasFilter
    val newButton: @Composable (Modifier) -> Unit = { placement ->
        val inArchive = state.tab == NoteTab.Archive
        val interaction = remember { MutableInteractionSource() }
        val pressed by interaction.collectIsPressedAsState()
        val corner by animateDpAsState(
            targetValue = if (pressed) 12.dp else 22.dp,
            animationSpec = MaterialTheme.motionScheme.fastSpatialSpec(),
            label = "fabCorner",
        )
        val rotation by animateFloatAsState(
            targetValue = if (pressed) 35f else 0f,
            animationSpec = MaterialTheme.motionScheme.fastSpatialSpec(),
            label = "fabRotate",
        )
        val fabBg by animateColorAsState(
            targetValue = if (inArchive) colors.surfaceContainerHigh else colors.primary,
            animationSpec = tween(220),
            label = "fabBg",
        )
        val fabFg by animateColorAsState(
            targetValue = if (inArchive) colors.error else colors.onPrimary,
            animationSpec = tween(220),
            label = "fabFg",
        )
        Surface(
            onClick = if (inArchive) onEmptyArchive else onCreateNote,
            interactionSource = interaction,
            modifier = placement.heightIn(min = 56.dp),
            color = fabBg,
            contentColor = fabFg,
            shape = RoundedCornerShape(corner),
            shadowElevation = if (pressed) 2.dp else 5.dp,
        ) {
            AnimatedContent(
                targetState = inArchive to state.inVault,
                transitionSpec = {
                    (slideInVertically(tween(220)) { it / 3 } + fadeIn(tween(200)))
                        .togetherWith(slideOutVertically(tween(130)) { -it / 3 } + fadeOut(tween(120)))
                },
                label = "fabActionContent",
            ) { (archiveAction, privateScope) ->
                Row(
                    modifier = Modifier.padding(horizontal = 20.dp, vertical = 12.dp),
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Icon(
                        imageVector = if (archiveAction) Icons.Rounded.DeleteOutline else Icons.Rounded.Add,
                        contentDescription = null,
                        modifier = Modifier
                            .size(24.dp)
                            .rotate(if (archiveAction) 0f else rotation),
                    )
                    Text(
                        text = when {
                            archiveAction && privateScope -> "Empty private archive"
                            archiveAction -> "Empty archive"
                            privateScope -> "New private note"
                            else -> "New note"
                        },
                        style = MaterialTheme.typography.titleSmall,
                    )
                }
            }
        }
    }

    Box(
        modifier = Modifier
            .fillMaxSize()
            .background(colors.surface),
    ) {
        Column(modifier = Modifier.fillMaxSize()) {
            // 1. Full-bleed Top Strip
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .background(topStripBg)
                    .windowInsetsPadding(WindowInsets.statusBarsIgnoringVisibility)
                    .padding(horizontal = 16.dp),
            ) {
                AnimatedContent(
                    targetState = state.multiMode to state.inVault,
                    transitionSpec = {
                        (fadeIn(tween(150)) togetherWith fadeOut(tween(110))).using(null)
                    },
                    label = "homeHeader",
                ) { (isMulti, inVault) ->
                    if (isMulti) {
                        BulkSelectionBar(
                            count = state.bulkSelected.size,
                            inArchive = state.tab == NoteTab.Archive,
                            onClose = onToggleMulti,
                            onSelectAll = onSelectAll,
                            onBulkPin = onBulkPin,
                            onBulkDone = onBulkDone,
                            onBulkDelete = onBulkDelete,
                        )
                    } else {
                        HomeTopBar(
                            inVault = inVault,
                            vaultUnlocked = state.vaultStatus.unlocked,
                            remainingSecs = state.vaultStatus.remainingSecs?.toLong(),
                            dynamicColor = state.androidPrefs.dynamicColor,
                            syncState = state.syncState,
                            onHomeClick = onExitVault,
                            onVaultClick = if (inVault) onLockVault else onOpenVault,
                            onSyncClick = { onNavigate(ScreenRoute.Sync) },
                            updateAvailable = state.appUpdate.available,
                            onSettingsClick = { onNavigate(ScreenRoute.Settings) },
                        )
                    }
                }
            }
            if (state.inVault) {
                HorizontalDivider(color = colors.outlineVariant.copy(alpha = 0.65f))
            }

            Column(
                modifier = Modifier
                    .weight(1f)
                    .fillMaxWidth()
                    .padding(horizontal = 16.dp)
                    .padding(top = 12.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                if (!empty) {
                    val searchPlaceholder = when (val tag = state.tagFilter) {
                        null -> when {
                            state.tab == NoteTab.Archive && state.inVault -> "Search private archive…"
                            state.tab == NoteTab.Archive -> "Search archive…"
                            state.inVault -> "Search private notes…"
                            else -> "Search notes…"
                        }
                        else -> when {
                            state.tab == NoteTab.Archive && state.inVault -> "Search private archive in #$tag…"
                            state.tab == NoteTab.Archive -> "Search archive in #$tag…"
                            state.inVault -> "Search private notes in #$tag…"
                            else -> "Search in #$tag…"
                        }
                    }
                    // 2. Full-width 56dp Pill Search Bar
                    OrbitSearchBar(
                        query = state.searchQuery,
                        placeholder = searchPlaceholder,
                        onQueryChange = onSearchChange,
                    )

                }
                // Keep Active/Archived navigation visible even in an empty view.
                FilterChipsRow(
                    activeTab = state.tab,
                    activeTag = state.tagFilter,
                    multiMode = state.multiMode,
                    onSelectTab = onSelectTab,
                    onOpenTagFilter = onOpenTagFilter,
                    onToggleMulti = onToggleMulti,
                )
                Box(Modifier.weight(1f).fillMaxWidth()) {
                    val collectionSnapshot = Triple(
                        Triple(state.inVault, state.tab, state.notes.isEmpty()),
                        pinned,
                        others,
                    )
                    AnimatedContent(
                        targetState = collectionSnapshot,
                        contentKey = { it.first },
                        transitionSpec = {
                            val (fromVault, fromTab, _) = initialState.first
                            val (toVault, toTab, _) = targetState.first
                            if (fromVault == toVault && fromTab != toTab) {
                                val dir = if (toTab == NoteTab.Archive) 1 else -1
                                (slideInHorizontally(tween(200)) { dir * it / 8 } + fadeIn(tween(190)))
                                    .togetherWith(
                                        slideOutHorizontally(tween(130)) { -dir * it / 12 } + fadeOut(tween(110)),
                                    )
                            } else {
                                fadeIn(tween(180)) togetherWith fadeOut(tween(120))
                            }
                        },
                        label = "notesCollection",
                    ) { (scope, snapPinned, snapOthers) ->
                        val (snapInVault, snapTab, isEmpty) = scope
                        if (isEmpty) {
                            Column(
                                modifier = Modifier.fillMaxSize(),
                                horizontalAlignment = Alignment.CenterHorizontally,
                            ) {
                                NotesEmptyState(
                                    hasFilter = hasFilter,
                                    searchQuery = state.searchQuery,
                                    activeTag = state.tagFilter,
                                    inArchive = snapTab == NoteTab.Archive,
                                    inVault = snapInVault,
                                    onClearFilters = onClearFilters,
                                    newButton = { newButton(Modifier) },
                                    modifier = Modifier.weight(1f),
                                )
                            }
                        } else {
                            // Animate edits within a list, never carry outgoing cards across tabs or vaults.
                            key(listState) {
                                LazyColumn(
                                    state = listState,
                                    modifier = Modifier.fillMaxSize(),
                                    contentPadding = PaddingValues(top = 2.dp, bottom = 108.dp),
                                    verticalArrangement = Arrangement.spacedBy(10.dp),
                                ) {
                                    if (snapPinned.isNotEmpty()) {
                                        item(key = "hdr-pinned") {
                                            GroupSectionHeader(
                                                icon = Icons.Outlined.PushPin,
                                                label = "Pinned",
                                                tint = if (state.androidPrefs.dynamicColor) colors.primary else orbit.warn,
                                                modifier = Modifier.animateItem(),
                                            )
                                        }
                                        items(snapPinned, key = { it.id }) { note ->
                                            OrbitNoteCard(
                                                modifier = Modifier.animateItem(),
                                                note = note,
                                                tileBg = orbit.tileColor(note.colorIndex.toInt()),
                                                multiMode = state.multiMode,
                                                isSelected = note.id in state.bulkSelected,
                                                onClick = {
                                                    if (state.multiMode) onToggleBulkNote(note.id)
                                                    else onOpenNote(note.id)
                                                },
                                                onLongClick = { onToggleBulkNote(note.id) },
                                            )
                                        }
                                    }

                                    if (snapOthers.isNotEmpty()) {
                                        if (snapPinned.isNotEmpty()) item(key = "hdr-others") {
                                            GroupSectionHeader(
                                                icon = Icons.Outlined.Schedule,
                                                label = "Recent",
                                                modifier = Modifier
                                                    .animateItem()
                                                    .padding(top = if (snapPinned.isNotEmpty()) 6.dp else 0.dp),
                                            )
                                        }
                                        items(snapOthers, key = { it.id }) { note ->
                                            OrbitNoteCard(
                                                modifier = Modifier.animateItem(),
                                                note = note,
                                                tileBg = orbit.tileColor(note.colorIndex.toInt()),
                                                multiMode = state.multiMode,
                                                isSelected = note.id in state.bulkSelected,
                                                onClick = {
                                                    if (state.multiMode) onToggleBulkNote(note.id)
                                                    else onOpenNote(note.id)
                                                },
                                                onLongClick = { onToggleBulkNote(note.id) },
                                            )
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        if (!state.multiMode && state.notes.isNotEmpty() && (state.tab == NoteTab.Active || !hasFilter)) {
            newButton(Modifier.align(Alignment.BottomEnd)
                .windowInsetsPadding(WindowInsets.navigationBarsIgnoringVisibility)
                .padding(end = 20.dp, bottom = 22.dp))
        }
    }
}

@Composable
private fun HomeTopBar(
    inVault: Boolean,
    vaultUnlocked: Boolean,
    remainingSecs: Long?,
    dynamicColor: Boolean,
    syncState: FfiSyncState,
    onHomeClick: () -> Unit,
    onVaultClick: () -> Unit,
    onSyncClick: () -> Unit,
    updateAvailable: Boolean,
    onSettingsClick: () -> Unit,
) {
    val colors = MaterialTheme.colorScheme
    val syncing = syncState is FfiSyncState.Syncing
    val hasError = syncState is FfiSyncState.Error
    val spinTransition = rememberInfiniteTransition(label = "syncSpin")
    val spinAngle by spinTransition.animateFloat(
        initialValue = 0f,
        targetValue = 360f,
        animationSpec = infiniteRepeatable(
            animation = tween(durationMillis = 1150, easing = LinearEasing),
            repeatMode = RepeatMode.Restart,
        ),
        label = "syncAngle",
    )

    val idleIconBg = if (inVault) colors.surface.copy(alpha = 0.72f) else colors.surfaceContainer

    Row(
        modifier = Modifier
            .fillMaxWidth()
            .height(68.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        // The private heading returns to regular notes.
        Row(
            modifier = Modifier
                .weight(1f)
                .clip(RoundedCornerShape(14.dp))
                .then(
                    if (inVault) Modifier.clickable(onClick = onHomeClick) else Modifier
                )
                .padding(vertical = 6.dp, horizontal = 2.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            if (!vaultUnlocked) {
                OrbitMark(
                    size = 29.dp,
                    tint = if (dynamicColor) colors.primary else null,
                )
            }
            Text(
                text = "AeroNote",
                style = if (vaultUnlocked) MaterialTheme.typography.headlineSmall else MaterialTheme.typography.displaySmall,
                color = colors.onSurface,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }

        // State-based padlock button: closed (`Lock`) while locked, smoothly expands into
        // `[ 🔓 4:59 ]` coral pill while unlocked.
        val lockBg by animateColorAsState(
            targetValue = when {
                inVault -> colors.tertiary
                vaultUnlocked -> colors.tertiaryContainer
                else -> idleIconBg
            },
            animationSpec = tween(220),
            label = "lockPillBg",
        )
        val lockFg by animateColorAsState(
            targetValue = when {
                inVault -> colors.onTertiary
                vaultUnlocked -> colors.onTertiaryContainer
                else -> colors.onSurface
            },
            animationSpec = tween(220),
            label = "lockPillFg",
        )
        Surface(
            onClick = onVaultClick,
            modifier = Modifier.height(46.dp),
            shape = CircleShape,
            color = lockBg,
            contentColor = lockFg,
        ) {
            Row(
                modifier = Modifier.padding(horizontal = if (vaultUnlocked) 13.dp else 12.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.Center,
            ) {
                AnimatedContent(
                    targetState = vaultUnlocked,
                    transitionSpec = {
                        (scaleIn(initialScale = 0.72f, animationSpec = tween(200)) + fadeIn(tween(180)))
                            .togetherWith(
                                scaleOut(targetScale = 0.72f, animationSpec = tween(120)) + fadeOut(tween(120)),
                            )
                    },
                    label = "vaultLockIcon",
                ) { unlocked ->
                    Icon(
                        imageVector = if (unlocked) Icons.Outlined.LockOpen else Icons.Outlined.Lock,
                        contentDescription = when {
                            inVault -> "Lock private notes"
                            unlocked -> "Open private notes"
                            else -> "Unlock private notes"
                        },
                        modifier = Modifier.size(20.dp),
                    )
                }
                AnimatedVisibility(
                    visible = vaultUnlocked,
                    enter = expandHorizontally(tween(240)) + fadeIn(tween(180, 60)),
                    exit = shrinkHorizontally(tween(200)) + fadeOut(tween(120)),
                ) {
                    Text(
                        text = remainingSecs?.let { formatCountdown(it) } ?: "Lock",
                        fontFamily = DmMonoFamily,
                        fontSize = 12.5.sp,
                        fontWeight = FontWeight.SemiBold,
                        maxLines = 1,
                        modifier = Modifier.padding(start = 6.dp),
                    )
                }
            }
        }

        // Sync status button
        Surface(
            onClick = onSyncClick,
            modifier = Modifier.size(46.dp),
            shape = CircleShape,
            color = when {
                hasError -> colors.errorContainer
                syncing -> colors.primaryContainer
                else -> idleIconBg
            },
            contentColor = when {
                hasError -> colors.error
                syncing -> colors.primary
                else -> colors.onSurfaceVariant
            },
        ) {
            Box(contentAlignment = Alignment.Center) {
                Icon(
                    imageVector = Icons.Outlined.Sync,
                    contentDescription = "Sync",
                    modifier = Modifier
                        .size(22.dp)
                        .rotate(if (syncing) spinAngle else 0f),
                )
            }
        }

        // Settings button
        CircleActionButton(
            icon = Icons.Outlined.Settings,
            contentDescription = if (updateAvailable) "Settings · Update available" else "Settings",
            containerColor = if (updateAvailable) colors.primaryContainer else idleIconBg,
            contentColor = if (updateAvailable) colors.onPrimaryContainer else colors.onSurface,
            onClick = onSettingsClick,
        )
    }
}

@Composable
fun CircleActionButton(
    icon: ImageVector,
    contentDescription: String,
    containerColor: Color,
    contentColor: Color,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
) {
    Surface(
        onClick = onClick,
        modifier = modifier.size(46.dp),
        shape = CircleShape,
        color = containerColor,
        contentColor = contentColor,
    ) {
        Box(contentAlignment = Alignment.Center) {
            Icon(
                imageVector = icon,
                contentDescription = contentDescription,
                modifier = Modifier.size(21.dp),
            )
        }
    }
}

@Composable
private fun BulkSelectionBar(
    count: Int,
    inArchive: Boolean,
    onClose: () -> Unit,
    onSelectAll: () -> Unit,
    onBulkPin: () -> Unit,
    onBulkDone: () -> Unit,
    onBulkDelete: () -> Unit,
) {
    val colors = MaterialTheme.colorScheme
    Box(
        modifier = Modifier
            .fillMaxWidth()
            .height(68.dp),
        contentAlignment = Alignment.Center,
    ) {
        Surface(
            modifier = Modifier
                .fillMaxWidth()
                .height(54.dp),
            shape = RoundedCornerShape(24.dp),
            color = colors.primaryContainer,
            contentColor = colors.onPrimaryContainer,
        ) {
            Row(
                modifier = Modifier
                    .fillMaxSize()
                    .padding(horizontal = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                IconButton(onClick = onClose) {
                    Icon(Icons.Rounded.Close, contentDescription = "Cancel selection")
                }
                Text(
                    text = "$count selected",
                    style = MaterialTheme.typography.titleSmall,
                    fontWeight = FontWeight.Bold,
                    modifier = Modifier.weight(1f),
                )
                IconButton(onClick = onSelectAll) {
                    Icon(Icons.Outlined.SelectAll, contentDescription = "Select all")
                }
                if (!inArchive) {
                    IconButton(onClick = onBulkPin, enabled = count > 0) {
                        Icon(Icons.Outlined.PushPin, contentDescription = "Toggle pins")
                    }
                }
                IconButton(onClick = onBulkDone, enabled = count > 0) {
                    Icon(
                        if (inArchive) Icons.Rounded.Unarchive else Icons.Rounded.Archive,
                        contentDescription = if (inArchive) "Unarchive" else "Archive",
                    )
                }
                IconButton(onClick = onBulkDelete, enabled = count > 0) {
                    Icon(
                        Icons.Rounded.DeleteOutline,
                        contentDescription = "Delete selected",
                        tint = if (count > 0) colors.error else colors.onPrimaryContainer.copy(alpha = 0.4f),
                    )
                }
            }
        }
    }
}

@Composable
private fun OrbitSearchBar(
    query: String,
    placeholder: String,
    onQueryChange: (String) -> Unit,
) {
    val colors = MaterialTheme.colorScheme
    val haptics = rememberOrbitHaptics()
    Surface(
        modifier = Modifier
            .fillMaxWidth()
            .height(54.dp),
        shape = CircleShape,
        color = colors.surfaceContainerHigh,
    ) {
        Row(
            modifier = Modifier
                .fillMaxSize()
                .padding(start = 18.dp, end = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Icon(
                imageVector = Icons.Rounded.Search,
                contentDescription = "Search",
                tint = colors.onSurfaceVariant,
                modifier = Modifier.size(22.dp),
            )
            Box(
                modifier = Modifier.weight(1f),
                contentAlignment = Alignment.CenterStart,
            ) {
                if (query.isEmpty()) {
                    Text(
                        text = placeholder,
                        style = MaterialTheme.typography.bodyLarge,
                        color = colors.onSurfaceVariant,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                BasicTextField(
                    value = query,
                    onValueChange = onQueryChange,
                    singleLine = true,
                    textStyle = MaterialTheme.typography.bodyLarge.copy(color = colors.onSurface),
                    cursorBrush = SolidColor(colors.primary),
                    modifier = Modifier.fillMaxWidth(),
                )
            }
            if (query.isNotEmpty()) {
                IconButton(onClick = { haptics.tick(); onQueryChange("") }) {
                    Icon(
                        imageVector = Icons.Rounded.Close,
                        contentDescription = "Clear search",
                        tint = colors.onSurfaceVariant,
                        modifier = Modifier.size(20.dp),
                    )
                }
            }
        }
    }
}

@Composable
private fun FilterChipsRow(
    activeTab: NoteTab,
    activeTag: String?,
    multiMode: Boolean,
    onSelectTab: (NoteTab) -> Unit,
    onOpenTagFilter: () -> Unit,
    onToggleMulti: () -> Unit,
) {
    val colors = MaterialTheme.colorScheme
    BoxWithConstraints(Modifier.fillMaxWidth()) {
        val fontScale = LocalDensity.current.fontScale
        val narrow = maxWidth < 345.dp * fontScale
        val stacked = maxWidth < 245.dp * fontScale

        Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
            if (stacked) {
                CollectionTabs(
                    activeTab = activeTab,
                    onSelectTab = onSelectTab,
                    modifier = Modifier.fillMaxWidth(),
                )
            }
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                if (!stacked) {
                    CollectionTabs(
                        activeTab = activeTab,
                        onSelectTab = onSelectTab,
                        modifier = Modifier.weight(1f),
                    )
                }
                if (narrow && !stacked) {
                    CircleActionButton(
                        icon = Icons.Rounded.Tag,
                        contentDescription = activeTag?.let { "Filter by tag, #$it" } ?: "Filter by tag",
                        containerColor = if (activeTag == null) colors.surfaceContainerHigh else colors.primaryContainer,
                        contentColor = colors.onSurfaceVariant,
                        onClick = onOpenTagFilter,
                    )
                } else {
                    ExpressiveFilterChip(
                        label = activeTag?.let { "#$it" } ?: "Tags",
                        selected = activeTag != null,
                        leadingIcon = Icons.Rounded.Tag,
                        trailingIcon = Icons.Rounded.KeyboardArrowDown,
                        onClick = onOpenTagFilter,
                    )
                }
                if (stacked) {
                    Spacer(Modifier.weight(1f))
                }
                CircleActionButton(
                    icon = Icons.Outlined.SelectAll,
                    contentDescription = "Select notes",
                    containerColor = if (multiMode) colors.primaryContainer else Color.Transparent,
                    contentColor = if (multiMode) colors.primary else colors.onSurfaceVariant,
                    onClick = onToggleMulti,
                )
            }
        }
    }
}

@Composable
private fun CollectionTabs(
    activeTab: NoteTab,
    onSelectTab: (NoteTab) -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = MaterialTheme.colorScheme
    Row(modifier = modifier, horizontalArrangement = Arrangement.spacedBy(3.dp)) {
        for (tab in listOf(NoteTab.Active, NoteTab.Archive)) {
            val isSelected = tab == activeTab
            val innerCorner by animateDpAsState(
                targetValue = if (isSelected) 24.dp else 7.dp,
                animationSpec = MaterialTheme.motionScheme.fastSpatialSpec(),
                label = "tabShape",
            )
            val startCorner = if (tab == NoteTab.Active) 24.dp else innerCorner
            val endCorner = if (tab == NoteTab.Archive) 24.dp else innerCorner
            val background by animateColorAsState(
                targetValue = if (isSelected) colors.primaryContainer else colors.surfaceContainerHigh,
                animationSpec = MaterialTheme.motionScheme.fastEffectsSpec(),
                label = "tabColor",
            )
            Surface(
                onClick = { if (!isSelected) onSelectTab(tab) },
                modifier = Modifier
                    .weight(if (tab == NoteTab.Active) 0.88f else 1f)
                    .heightIn(min = 48.dp)
                    .semantics { selected = isSelected },
                shape = RoundedCornerShape(
                    topStart = startCorner,
                    topEnd = endCorner,
                    bottomEnd = endCorner,
                    bottomStart = startCorner,
                ),
                color = background,
                contentColor = if (isSelected) colors.onPrimaryContainer else colors.onSurfaceVariant,
            ) {
                Box(contentAlignment = Alignment.Center) {
                    Text(
                        text = if (tab == NoteTab.Active) "Active" else "Archived",
                        style = MaterialTheme.typography.labelLarge,
                        fontWeight = FontWeight.Bold,
                    )
                }
            }
        }
    }
}

@Composable
private fun ExpressiveFilterChip(
    label: String,
    selected: Boolean,
    leadingIcon: ImageVector? = null,
    trailingIcon: ImageVector? = null,
    onClick: () -> Unit,
) {
    val colors = MaterialTheme.colorScheme
    val cornerRadius by animateDpAsState(
        targetValue = if (selected) 12.dp else 23.dp,
        animationSpec = MaterialTheme.motionScheme.fastSpatialSpec(),
        label = "chipCorner",
    )

    Surface(
        onClick = onClick,
        modifier = Modifier
            .height(44.dp)
            .widthIn(max = 108.dp),
        shape = RoundedCornerShape(cornerRadius),
        color = animateColorAsState(
            if (selected) colors.primary else colors.surfaceContainerHigh,
            label = "filterBackground",
        ).value,
        contentColor = animateColorAsState(
            if (selected) colors.onPrimary else colors.onSurfaceVariant,
            label = "filterLabel",
        ).value,
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 13.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(5.dp),
        ) {
            if (leadingIcon != null) {
                Icon(
                    imageVector = leadingIcon,
                    contentDescription = null,
                    modifier = Modifier.size(16.dp),
                )
            }
            Text(
                text = label,
                style = MaterialTheme.typography.labelLarge,
                fontWeight = FontWeight.Bold,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            if (trailingIcon != null) {
                Icon(
                    imageVector = trailingIcon,
                    contentDescription = null,
                    modifier = Modifier.size(16.dp),
                )
            }
        }
    }
}

@Composable
private fun GroupSectionHeader(
    icon: ImageVector,
    label: String,
    tint: Color = MaterialTheme.colorScheme.primary,
    modifier: Modifier = Modifier,
) {
    Row(
        modifier = modifier
            .fillMaxWidth()
            .padding(horizontal = 6.dp, vertical = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Icon(
            imageVector = icon,
            contentDescription = null,
            tint = tint,
            modifier = Modifier.size(17.dp),
        )
        Text(
            text = label,
            style = MaterialTheme.typography.labelLarge,
            fontWeight = FontWeight.Bold,
            color = tint,
        )
    }
}

@OptIn(ExperimentalFoundationApi::class, ExperimentalLayoutApi::class)
@Composable
private fun OrbitNoteCard(
    note: FfiNoteSummary,
    tileBg: Color,
    multiMode: Boolean,
    isSelected: Boolean,
    onClick: () -> Unit,
    onLongClick: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = MaterialTheme.colorScheme
    val orbit = LocalOrbitColors.current
    val title = note.title.trim().ifEmpty { "Untitled" }
    val archivedCard = note.done
    val cardBg = if (archivedCard) lerp(tileBg, colors.surfaceContainer, 0.64f) else tileBg
    val titleColor = if (archivedCard) orbit.tileInk.copy(alpha = 0.84f) else orbit.tileInk
    val previewColor = if (archivedCard) orbit.tileInk.copy(alpha = 0.64f) else orbit.tileInk.copy(alpha = 0.86f)

    Surface(
        modifier = modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(24.dp))
            .semantics { if (multiMode) selected = isSelected }
            .combinedClickable(
                onClick = onClick,
                onLongClick = onLongClick,
            ),
        shape = RoundedCornerShape(24.dp),
        color = cardBg,
        border = when {
            isSelected -> BorderStroke(2.5.dp, colors.primary)
            archivedCard -> BorderStroke(1.dp, colors.outlineVariant)
            else -> null
        },
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.Top,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Text(
                    text = title,
                    style = MaterialTheme.typography.titleMedium,
                    color = titleColor,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                Row(
                    modifier = Modifier.padding(top = 3.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(5.dp),
                ) {
                    if (note.hasConflict) {
                        Box(
                            modifier = Modifier
                                .size(8.dp)
                                .clip(CircleShape)
                                .background(orbit.warn),
                        )
                    }
                    if (note.agentWritten) {
                        Icon(
                            painter = painterResource(R.drawable.ic_bot_message_square),
                            contentDescription = "Edited by AI",
                            tint = orbit.tileMuted,
                            modifier = Modifier.size(14.dp),
                        )
                    }
                    Text(
                        text = formatRelativeTime(note.updatedAtEpochMs),
                        style = MaterialTheme.typography.labelMedium,
                        color = orbit.tileMuted,
                    )
                }
            }

            if (note.preview.isNotBlank()) {
                Text(
                    text = note.preview,
                    style = MaterialTheme.typography.bodyMedium,
                    color = previewColor,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
            }

            if (note.taskPreviews.isNotEmpty()) {
                Column(verticalArrangement = Arrangement.spacedBy(5.dp)) {
                    note.taskPreviews.forEach { task ->
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            Box(
                                modifier = Modifier
                                    .size(17.dp)
                                    .clip(RoundedCornerShape(5.dp))
                                    .background(if (task.checked) colors.primary else Color.Transparent)
                                    .border(
                                        width = 1.75.dp,
                                        color = if (task.checked) colors.primary else orbit.tileInk,
                                        shape = RoundedCornerShape(5.dp),
                                    ),
                                contentAlignment = Alignment.Center,
                            ) {
                                if (task.checked) {
                                    Icon(
                                        imageVector = Icons.Rounded.Check,
                                        contentDescription = null,
                                        tint = colors.onPrimary,
                                        modifier = Modifier.size(10.dp),
                                    )
                                }
                            }
                            Text(
                                text = task.label,
                                style = MaterialTheme.typography.bodyMedium.copy(
                                    textDecoration = if (task.checked) TextDecoration.LineThrough else null,
                                ),
                                color = if (task.checked) orbit.tileMuted else orbit.tileInk,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                    }
                }
            }

            if (note.tags.isNotEmpty() || note.taskTotal > 0u) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    FlowRow(
                        modifier = Modifier.weight(1f),
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                        verticalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        note.tags.take(4).forEach { tag ->
                            Row(
                                modifier = Modifier
                                    .height(26.dp)
                                    .clip(CircleShape)
                                    .background(orbit.cardTagBg)
                                    .padding(horizontal = 10.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(5.dp),
                            ) {
                                Box(
                                    modifier = Modifier
                                        .size(6.dp)
                                        .clip(CircleShape)
                                        .background(orbit.tagDotColor(tag)),
                                )
                                Text(
                                    text = "#$tag",
                                    style = MaterialTheme.typography.labelMedium,
                                    fontWeight = FontWeight.SemiBold,
                                    color = orbit.tileInk,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                )
                            }
                        }
                    }
                    if (note.taskTotal > 0u) {
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(4.dp),
                        ) {
                            Icon(
                                imageVector = Icons.Outlined.CheckBox,
                                contentDescription = null,
                                tint = orbit.tileMuted,
                                modifier = Modifier.size(15.dp),
                            )
                            Text(
                                text = "${note.taskDone}/${note.taskTotal}",
                                style = MaterialTheme.typography.labelMedium,
                                color = orbit.tileMuted,
                            )
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun NotesEmptyState(
    hasFilter: Boolean,
    searchQuery: String,
    activeTag: String?,
    inArchive: Boolean,
    inVault: Boolean,
    onClearFilters: () -> Unit,
    newButton: @Composable () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = MaterialTheme.colorScheme
    val trimmedQuery = searchQuery.trim()
    val hasQuery = trimmedQuery.isNotEmpty()
    val hasTag = activeTag != null
    Column(
        modifier = modifier.fillMaxWidth().padding(horizontal = 16.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(12.dp, Alignment.CenterVertically),
    ) {
        Icon(
            imageVector = when {
                hasFilter && hasTag && !hasQuery -> Icons.Rounded.Tag
                hasFilter -> Icons.Rounded.Search
                inArchive -> Icons.Rounded.Archive
                inVault -> Icons.Outlined.Lock
                else -> Icons.Outlined.Description
            },
            contentDescription = null,
            tint = colors.primary,
            modifier = Modifier.size(44.dp),
        )
        Text(
            text = when {
                hasQuery && hasTag -> "No matching notes"
                hasQuery -> "No notes matching \"$trimmedQuery\""
                hasTag -> "No notes tagged #$activeTag"
                inArchive && inVault -> "Your private archive is empty"
                inArchive -> "Your archive is empty"
                inVault -> "No private notes yet"
                else -> "No notes yet"
            },
            style = MaterialTheme.typography.titleMedium,
            color = colors.onSurface,
            textAlign = TextAlign.Center,
        )
        Text(
            text = when {
                hasQuery && hasTag -> "Try a different search or clear your filters."
                hasQuery -> "Try a different search term."
                hasTag -> "Try another tag or clear the filter."
                inArchive && inVault -> "Private notes you archive will appear here."
                inArchive -> "Notes you archive will appear here."
                inVault -> "Notes you create here stay locked behind your PIN."
                else -> "What’s on your mind?"
            },
            style = MaterialTheme.typography.bodyMedium,
            color = colors.onSurfaceVariant,
            textAlign = TextAlign.Center,
        )
        Spacer(modifier = Modifier.height(4.dp))
        if (!hasFilter && !inArchive) {
            newButton()
        } else if (hasFilter) Button(
            onClick = onClearFilters,
            modifier = Modifier.height(44.dp),
            shape = CircleShape,
            contentPadding = PaddingValues(horizontal = 22.dp),
            colors = ButtonDefaults.buttonColors(
                containerColor = colors.primary,
                contentColor = colors.onPrimary,
            ),
        ) {
            Text(
                text = when {
                    hasQuery && hasTag -> "Clear filters"
                    hasQuery -> "Clear search"
                    else -> "Clear tag"
                },
                style = MaterialTheme.typography.labelLarge,
            )
        }
    }
}
