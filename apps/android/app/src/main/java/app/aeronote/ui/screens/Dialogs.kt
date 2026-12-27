package app.aeronote.ui.screens

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.Check
import app.aeronote.ui.icons.Computer
import app.aeronote.ui.icons.ContentCopy
import app.aeronote.ui.icons.LinkOff
import app.aeronote.ui.icons.PhoneAndroid
import app.aeronote.ui.icons.QrCode2
import app.aeronote.ui.icons.Sync
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import app.aeronote.ffi.FfiDeviceKind
import app.aeronote.ffi.FfiPeerInfo
import app.aeronote.ui.components.QrCameraScannerView
import app.aeronote.ui.components.QrMatrixCanvas
import app.aeronote.ui.components.rememberOrbitHaptics
import app.aeronote.ui.state.ActiveDialog
import app.aeronote.ui.state.AeroNoteUiState
import app.aeronote.ui.state.formatRelativeTime
import app.aeronote.ui.theme.DmMonoFamily
import app.aeronote.ui.theme.LocalOrbitColors
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun AeroNoteDialogs(
    state: AeroNoteUiState,
    onDismiss: () -> Unit,
    onSelectTagFilter: (String?) -> Unit,
    onAddTag: (String) -> Unit,
    onRemoveTag: (String) -> Unit,
    onConfirmDelete: (String) -> Unit,
    onConfirmBulkDelete: () -> Unit,
    onRegeneratePair: () -> Unit,
    onPairQr: (uri: String) -> Unit,
    onPairPin: (peerId: String, pin: String) -> Unit,
    onUnpairPeer: (peerId: String) -> Unit,
    onClearPairError: () -> Unit,
    onCopyText: (text: String, label: String) -> Unit,
    onSaveDeviceName: (String) -> Unit,
    onSelectAutoLock: (Int) -> Unit,
) {
    val dialog = state.dialog ?: return
    val colors = MaterialTheme.colorScheme
    val orbit = LocalOrbitColors.current
    val haptics = rememberOrbitHaptics()
    LaunchedEffect(state.pairError) {
        if (state.pairError != null) haptics.reject()
    }

    when (dialog) {
        // Rendered inline as a unified MorphingSplitButton capsule inside NotesHomeScreen.
        ActiveDialog.NewNoteMenu -> Unit

        ActiveDialog.TagFilterSheet -> {
            ModalBottomSheet(
                onDismissRequest = onDismiss,
                containerColor = colors.surfaceContainerHigh,
                shape = RoundedCornerShape(topStart = 28.dp, topEnd = 28.dp),
            ) {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(horizontal = 20.dp)
                        .padding(bottom = 28.dp),
                    verticalArrangement = Arrangement.spacedBy(14.dp),
                ) {
                    Text(
                        text = "Filter by tag",
                        style = MaterialTheme.typography.titleMedium,
                        color = colors.onSurface,
                    )
                    FlowRow(
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        verticalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        val allSelected = state.tagFilter == null
                        Surface(
                            onClick = { onSelectTagFilter(null) },
                            shape = CircleShape,
                            color = if (allSelected) colors.primary else colors.surfaceContainer,
                            contentColor = if (allSelected) colors.onPrimary else colors.onSurface,
                            border = if (allSelected) null else BorderStroke(1.dp, colors.outlineVariant),
                        ) {
                            Row(
                                modifier = Modifier
                                    .height(38.dp)
                                    .padding(horizontal = 15.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(6.dp),
                            ) {
                                if (allSelected) Icon(Icons.Rounded.Check, null, Modifier.size(16.dp))
                                val allLabel = when {
                                    state.tab == app.aeronote.ui.state.NoteTab.Archive && state.inVault -> "All private archived notes"
                                    state.tab == app.aeronote.ui.state.NoteTab.Archive -> "All archived notes"
                                    state.inVault -> "All private notes"
                                    else -> "All notes"
                                }
                                Text(allLabel, style = MaterialTheme.typography.labelLarge, fontWeight = FontWeight.SemiBold)
                            }
                        }

                        state.tags.forEach { tc ->
                            val selected = state.tagFilter == tc.tag
                            Surface(
                                onClick = { onSelectTagFilter(tc.tag) },
                                shape = CircleShape,
                                color = if (selected) colors.primary else colors.surfaceContainer,
                                contentColor = if (selected) colors.onPrimary else colors.onSurface,
                                border = if (selected) null else BorderStroke(1.dp, colors.outlineVariant),
                            ) {
                                Row(
                                    modifier = Modifier
                                        .height(38.dp)
                                        .padding(start = 13.dp, end = 8.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(7.dp),
                                ) {
                                    Box(
                                        modifier = Modifier
                                            .size(7.dp)
                                            .clip(CircleShape)
                                            .background(if (selected) colors.onPrimary else orbit.tagDotColor(tc.tag)),
                                    )
                                    Text(
                                        text = "#${tc.tag}",
                                        style = MaterialTheme.typography.labelLarge,
                                        fontWeight = FontWeight.SemiBold,
                                    )
                                    Box(
                                        modifier = Modifier
                                            .clip(CircleShape)
                                            .background(
                                                if (selected) colors.onPrimary.copy(alpha = 0.22f)
                                                else colors.surfaceContainerHighest
                                            )
                                            .padding(horizontal = 7.dp, vertical = 2.dp),
                                        contentAlignment = Alignment.Center,
                                    ) {
                                        Text(
                                            text = tc.count.toString(),
                                            fontFamily = DmMonoFamily,
                                            fontSize = 11.sp,
                                            fontWeight = FontWeight.SemiBold,
                                            color = if (selected) colors.onPrimary else colors.onSurfaceVariant,
                                        )
                                    }
                                }
                            }
                        }
                    }
                    if (state.tags.isEmpty()) {
                        Text(
                            text = "No tags yet. Add tags inside any note.",
                            style = MaterialTheme.typography.bodyMedium,
                            color = colors.onSurfaceVariant,
                        )
                    }
                }
            }
        }

        ActiveDialog.AddTag -> {
            var draft by remember { mutableStateOf("") }
            val activeTags = state.activeNote?.tags.orEmpty().toSet()
            val cleanedDraft = draft.trim().removePrefix("#")

            ModalBottomSheet(
                onDismissRequest = onDismiss,
                containerColor = colors.surfaceContainerHigh,
                shape = RoundedCornerShape(topStart = 28.dp, topEnd = 28.dp),
            ) {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(horizontal = 20.dp)
                        .padding(bottom = 28.dp),
                    verticalArrangement = Arrangement.spacedBy(16.dp),
                ) {
                    Text(
                        text = "Tags",
                        style = MaterialTheme.typography.titleMedium,
                        color = colors.onSurface,
                    )

                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(10.dp),
                    ) {
                        OutlinedTextField(
                            value = draft,
                            onValueChange = { draft = it },
                            singleLine = true,
                            placeholder = { Text("New tag name") },
                            prefix = { Text("#", fontWeight = FontWeight.Bold, color = colors.primary) },
                            shape = RoundedCornerShape(18.dp),
                            keyboardOptions = KeyboardOptions(imeAction = ImeAction.Done),
                            keyboardActions = KeyboardActions(
                                onDone = {
                                    if (cleanedDraft.isNotEmpty()) {
                                        onAddTag(cleanedDraft)
                                        draft = ""
                                    }
                                }
                            ),
                            modifier = Modifier.weight(1f),
                        )
                        Button(
                            onClick = {
                                if (cleanedDraft.isNotEmpty()) {
                                    onAddTag(cleanedDraft)
                                    draft = ""
                                }
                            },
                            enabled = cleanedDraft.isNotEmpty(),
                            modifier = Modifier.height(52.dp),
                            shape = CircleShape,
                            contentPadding = PaddingValues(horizontal = 18.dp),
                        ) {
                            Icon(Icons.Rounded.Add, contentDescription = null, modifier = Modifier.size(18.dp))
                            Spacer(Modifier.width(4.dp))
                            Text("Add", fontWeight = FontWeight.Bold)
                        }
                    }

                    if (state.tags.isNotEmpty()) {
                        Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                            Text(
                                text = "Existing tags",
                                style = MaterialTheme.typography.labelLarge,
                                color = colors.onSurfaceVariant,
                            )
                            FlowRow(
                                horizontalArrangement = Arrangement.spacedBy(8.dp),
                                verticalArrangement = Arrangement.spacedBy(8.dp),
                            ) {
                                state.tags.forEach { tc ->
                                    val attached = tc.tag in activeTags
                                    Surface(
                                        onClick = {
                                            if (attached) onRemoveTag(tc.tag) else onAddTag(tc.tag)
                                        },
                                        shape = CircleShape,
                                        color = if (attached) colors.primaryContainer else colors.surfaceContainer,
                                        contentColor = if (attached) colors.primary else colors.onSurface,
                                        border = BorderStroke(
                                            1.dp,
                                            if (attached) colors.primary.copy(alpha = 0.45f) else colors.outlineVariant,
                                        ),
                                    ) {
                                        Row(
                                            modifier = Modifier
                                                .height(36.dp)
                                                .padding(horizontal = 13.dp),
                                            verticalAlignment = Alignment.CenterVertically,
                                            horizontalArrangement = Arrangement.spacedBy(6.dp),
                                        ) {
                                            if (attached) {
                                                Icon(
                                                    imageVector = Icons.Rounded.Check,
                                                    contentDescription = null,
                                                    modifier = Modifier.size(15.dp),
                                                )
                                            } else {
                                                Box(
                                                    modifier = Modifier
                                                        .size(7.dp)
                                                        .clip(CircleShape)
                                                        .background(orbit.tagDotColor(tc.tag)),
                                                )
                                            }
                                            Text(
                                                text = "#${tc.tag}",
                                                style = MaterialTheme.typography.labelLarge,
                                                fontWeight = FontWeight.SemiBold,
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

        is ActiveDialog.ConfirmDelete -> {
            val heading = formatDeleteNoteHeading(resolveDeleteTitle(state, dialog.noteId))
            AlertDialog(
                onDismissRequest = onDismiss,
                shape = RoundedCornerShape(28.dp),
                title = {
                    Text(
                        text = heading,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                },
                text = {
                    Text("This note will be moved to trash and removed from synced devices.")
                },
                confirmButton = {
                    Button(
                        onClick = { onConfirmDelete(dialog.noteId) },
                        modifier = Modifier.height(40.dp),
                        shape = CircleShape,
                        colors = ButtonDefaults.buttonColors(
                            containerColor = colors.error,
                            contentColor = colors.onError,
                        ),
                    ) { Text("Delete", fontWeight = FontWeight.Bold) }
                },
                dismissButton = {
                    TextButton(onClick = onDismiss) { Text("Cancel") }
                },
            )
        }

        ActiveDialog.ConfirmBulkDelete -> {
            val count = state.bulkSelected.size
            val heading = if (count == 1) {
                state.bulkSelected.firstOrNull()
                    ?.let { formatDeleteNoteHeading(resolveDeleteTitle(state, it)) }
                    ?: "Delete note?"
            } else {
                "Delete $count notes?"
            }
            AlertDialog(
                onDismissRequest = onDismiss,
                shape = RoundedCornerShape(28.dp),
                title = {
                    Text(
                        text = heading,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                },
                text = {
                    Text(
                        if (count == 1) {
                            "This note will be moved to trash and removed from synced devices."
                        } else {
                            "These $count notes will be moved to trash and removed from synced devices."
                        }
                    )
                },
                confirmButton = {
                    Button(
                        onClick = onConfirmBulkDelete,
                        modifier = Modifier.height(40.dp),
                        shape = CircleShape,
                        colors = ButtonDefaults.buttonColors(
                            containerColor = colors.error,
                            contentColor = colors.onError,
                        ),
                    ) { Text("Delete", fontWeight = FontWeight.Bold) }
                },
                dismissButton = {
                    TextButton(onClick = onDismiss) { Text("Cancel") }
                },
            )
        }

        ActiveDialog.ShowPairing -> {
            ShowPairingDialog(
                state = state,
                onDismiss = onDismiss,
                onRegenerate = onRegeneratePair,
                onCopyText = onCopyText,
            )
        }

        is ActiveDialog.PeerInfo -> {
            PeerInfoDialog(
                peer = state.peers.find { it.id == dialog.peerId },
                onDismiss = onDismiss,
                onCopyText = onCopyText,
                onUnpair = { peerId ->
                    onDismiss()
                    onUnpairPeer(peerId)
                },
            )
        }

        ActiveDialog.ScanQr -> {
            ScanQrDialog(
                state = state,
                onDismiss = onDismiss,
                onPairQr = onPairQr,
                onClearError = onClearPairError,
            )
        }

        is ActiveDialog.PairWithPeer -> {
            PairWithPeerDialog(
                state = state,
                dialog = dialog,
                onDismiss = onDismiss,
                onPairPin = onPairPin,
            )
        }

        ActiveDialog.EditDeviceName -> {
            var name by remember { mutableStateOf(state.localDevice?.deviceName ?: "AeroNote") }
            AlertDialog(
                onDismissRequest = onDismiss,
                shape = RoundedCornerShape(28.dp),
                title = { Text("Device name") },
                text = {
                    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        Text(
                            text = "Shown to nearby devices when pairing.",
                            style = MaterialTheme.typography.bodyMedium,
                            color = colors.onSurfaceVariant,
                        )
                        OutlinedTextField(
                            value = name,
                            onValueChange = { name = it },
                            singleLine = true,
                            label = { Text("Name") },
                            modifier = Modifier.fillMaxWidth(),
                        )
                    }
                },
                confirmButton = {
                    Button(
                        onClick = { onSaveDeviceName(name) },
                        enabled = name.trim().isNotEmpty(),
                        modifier = Modifier.height(40.dp),
                        shape = CircleShape,
                    ) { Text("Save", fontWeight = FontWeight.Bold) }
                },
                dismissButton = {
                    TextButton(onClick = onDismiss) { Text("Cancel") }
                },
            )
        }

        ActiveDialog.AutoLockPicker -> {
            val current = state.settings?.autoLockMinutes?.toInt() ?: 5
            AlertDialog(
                onDismissRequest = onDismiss,
                shape = RoundedCornerShape(28.dp),
                title = { Text("Auto-lock") },
                text = {
                    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        listOf(1, 5, 10, 15, 30).forEach { mins ->
                            val selected = current == mins
                            Surface(
                                onClick = { onSelectAutoLock(mins) },
                                shape = RoundedCornerShape(14.dp),
                                color = if (selected) colors.primaryContainer else Color.Transparent,
                            ) {
                                Row(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .padding(horizontal = 14.dp, vertical = 12.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.SpaceBetween,
                                ) {
                                    Text(
                                        text = "$mins min",
                                        style = MaterialTheme.typography.bodyLarge,
                                        fontWeight = if (selected) FontWeight.Bold else FontWeight.Normal,
                                        color = if (selected) colors.primary else colors.onSurface,
                                    )
                                    if (selected) {
                                        Icon(Icons.Rounded.Check, null, tint = colors.primary)
                                    }
                                }
                            }
                        }
                    }
                },
                confirmButton = {},
                dismissButton = {
                    TextButton(onClick = onDismiss) { Text("Close") }
                },
            )
        }
    }
}

private fun resolveDeleteTitle(state: AeroNoteUiState, noteId: String): String {
    val raw = state.activeNote?.takeIf { it.id == noteId }?.title
        ?: state.notes.find { it.id == noteId }?.title
        ?: ""
    return raw.trim().ifEmpty { "Untitled" }
}

private fun formatDeleteNoteHeading(title: String): String {
    val trimmed = title.trim().ifEmpty { "Untitled" }
    val display = if (trimmed.length > 22) "${trimmed.take(22).trimEnd()}…" else trimmed
    return "Delete \"$display\"?"
}

@Composable
private fun ShowPairingDialog(
    state: AeroNoteUiState,
    onDismiss: () -> Unit,
    onRegenerate: () -> Unit,
    onCopyText: (text: String, label: String) -> Unit,
) {
    val colors = MaterialTheme.colorScheme
    val qr = state.activeQr
    val pin = state.activePin
    val isLive = (qr != null || pin != null) && state.pairingRemainingSecs > 0

    AlertDialog(
        onDismissRequest = onDismiss,
        shape = RoundedCornerShape(28.dp),
        title = { Text("Pair a device", fontWeight = FontWeight.SemiBold) },
        text = {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .verticalScroll(rememberScrollState()),
                verticalArrangement = Arrangement.spacedBy(12.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
            ) {
                if (qr != null && isLive) {
                    Surface(
                        shape = RoundedCornerShape(22.dp),
                        color = Color.White,
                        tonalElevation = 1.dp,
                    ) {
                        Box(modifier = Modifier.padding(10.dp)) {
                            QrMatrixCanvas(
                                matrixSize = qr.matrixSize.toInt(),
                                modules = qr.modules,
                                size = 176.dp,
                            )
                        }
                    }
                } else {
                    Surface(
                        modifier = Modifier.size(196.dp),
                        shape = RoundedCornerShape(22.dp),
                        color = colors.surfaceContainer,
                        border = BorderStroke(1.dp, colors.outlineVariant),
                    ) {
                        Column(
                            modifier = Modifier.padding(16.dp),
                            verticalArrangement = Arrangement.spacedBy(8.dp, Alignment.CenterVertically),
                            horizontalAlignment = Alignment.CenterHorizontally,
                        ) {
                            Icon(
                                imageVector = Icons.Outlined.QrCode2,
                                contentDescription = null,
                                tint = colors.onSurfaceVariant,
                                modifier = Modifier.size(28.dp),
                            )
                            Text(
                                text = "Pairing code expired",
                                style = MaterialTheme.typography.bodySmall,
                                color = colors.onSurfaceVariant,
                            )
                        }
                    }
                }

                Text(
                    text = "Scan with AeroNote, or enter this code",
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.onSurfaceVariant,
                )

                if (pin != null && isLive) {
                    Surface(
                        onClick = { onCopyText(pin.pin, "pairing code") },
                        modifier = Modifier
                            .fillMaxWidth()
                            .height(58.dp),
                        shape = RoundedCornerShape(18.dp),
                        color = colors.primaryContainer,
                        border = BorderStroke(1.dp, colors.primary.copy(alpha = 0.25f)),
                    ) {
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(10.dp, Alignment.CenterHorizontally),
                        ) {
                            Text(
                                text = "${pin.pin.take(3)}  ${pin.pin.drop(3)}",
                                fontFamily = DmMonoFamily,
                                fontSize = 26.sp,
                                fontWeight = FontWeight.Bold,
                                color = colors.primary,
                            )
                            Icon(
                                imageVector = Icons.Rounded.ContentCopy,
                                contentDescription = "Copy code",
                                tint = colors.primary,
                                modifier = Modifier.size(16.dp),
                            )
                        }
                    }
                } else {
                    Surface(
                        modifier = Modifier
                            .fillMaxWidth()
                            .height(58.dp),
                        shape = RoundedCornerShape(18.dp),
                        color = colors.surfaceContainer,
                    ) {
                        Box(contentAlignment = Alignment.Center) {
                            Text(
                                text = "— — —  — — —",
                                fontFamily = DmMonoFamily,
                                fontSize = 20.sp,
                                color = colors.onSurfaceVariant,
                            )
                        }
                    }
                }

                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    Surface(
                        shape = CircleShape,
                        color = colors.surfaceContainer,
                    ) {
                        Text(
                            text = if (isLive) "${state.pairingRemainingSecs}s left" else "Expired",
                            fontFamily = DmMonoFamily,
                            fontSize = 12.sp,
                            color = colors.onSurfaceVariant,
                            modifier = Modifier.padding(horizontal = 12.dp, vertical = 6.dp),
                        )
                    }
                    if (qr != null && isLive) {
                        FilledTonalButton(
                            onClick = { onCopyText(qr.uri, "pairing link") },
                            modifier = Modifier.height(36.dp),
                            shape = CircleShape,
                            contentPadding = PaddingValues(horizontal = 14.dp),
                        ) {
                            Icon(Icons.Rounded.ContentCopy, null, Modifier.size(15.dp))
                            Spacer(Modifier.width(5.dp))
                            Text("Copy link", fontWeight = FontWeight.Bold)
                        }
                    } else {
                        Button(
                            onClick = onRegenerate,
                            modifier = Modifier.height(36.dp),
                            shape = CircleShape,
                            contentPadding = PaddingValues(horizontal = 16.dp),
                        ) {
                            Icon(Icons.Outlined.Sync, null, Modifier.size(15.dp))
                            Spacer(Modifier.width(5.dp))
                            Text("Refresh", fontWeight = FontWeight.Bold)
                        }
                    }
                }

                if (state.pairError != null) {
                    Text(
                        text = state.pairError,
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.error,
                    )
                }
            }
        },
        confirmButton = {},
        dismissButton = {
            TextButton(onClick = onDismiss) { Text("Done") }
        },
    )
}

@Composable
private fun PeerInfoDialog(
    peer: FfiPeerInfo?,
    onDismiss: () -> Unit,
    onCopyText: (text: String, label: String) -> Unit,
    onUnpair: (peerId: String) -> Unit,
) {
    val colors = MaterialTheme.colorScheme
    val orbit = LocalOrbitColors.current

    AlertDialog(
        onDismissRequest = onDismiss,
        shape = RoundedCornerShape(28.dp),
        title = { Text("Device info", fontWeight = FontWeight.SemiBold) },
        text = {
            if (peer == null) {
                Text("This device is no longer paired.", color = colors.onSurfaceVariant)
            } else {
                val dateFmt = remember { SimpleDateFormat("MMM d, yyyy", Locale.getDefault()) }
                val peerIp = peer.localIp
                val ipLabel = when {
                    peerIp != null && peer.online -> peerIp
                    peerIp != null -> "$peerIp (last seen)"
                    peer.online -> "Local network"
                    else -> "Unavailable offline"
                }
                val syncedLabel = peer.lastSyncedAtEpochMs?.let { formatRelativeTime(it) } ?: "Not synced yet"
                val pairedLabel = peer.pairedAtEpochMs?.let { dateFmt.format(Date(it)) } ?: "Paired"

                Column(
                    modifier = Modifier.fillMaxWidth(),
                    verticalArrangement = Arrangement.spacedBy(14.dp),
                ) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        Box(
                            modifier = Modifier
                                .size(44.dp)
                                .clip(RoundedCornerShape(15.dp))
                                .background(if (peer.online) colors.primaryContainer else colors.surfaceContainerHigh),
                            contentAlignment = Alignment.Center,
                        ) {
                            Icon(
                                imageVector = if (peer.deviceKind == FfiDeviceKind.MOBILE) {
                                    Icons.Outlined.PhoneAndroid
                                } else {
                                    Icons.Outlined.Computer
                                },
                                contentDescription = null,
                                tint = if (peer.online) colors.primary else colors.onSurfaceVariant,
                                modifier = Modifier.size(22.dp),
                            )
                        }
                        Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                            Text(
                                text = peer.name,
                                style = MaterialTheme.typography.titleMedium,
                                fontWeight = FontWeight.SemiBold,
                                color = colors.onSurface,
                            )
                            Row(
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(6.dp),
                            ) {
                                Box(
                                    modifier = Modifier
                                        .size(8.dp)
                                        .clip(CircleShape)
                                        .background(if (peer.online) orbit.positive else colors.outline),
                                )
                                Text(
                                    text = if (peer.online) "Online" else "Offline",
                                    style = MaterialTheme.typography.bodySmall,
                                    color = if (peer.online) orbit.positive else colors.onSurfaceVariant,
                                )
                            }
                        }
                    }

                    Surface(
                        modifier = Modifier.fillMaxWidth(),
                        shape = RoundedCornerShape(18.dp),
                        color = colors.surfaceContainer,
                    ) {
                        Column(modifier = Modifier.fillMaxWidth()) {
                            PeerInfoRow(
                                label = "Type",
                                value = if (peer.deviceKind == FfiDeviceKind.MOBILE) "Phone" else "Computer",
                                mono = false,
                                divider = false,
                            )
                            PeerInfoRow(label = "Local IP", value = ipLabel, mono = true, divider = true)
                            PeerInfoRow(label = "Last synced", value = syncedLabel, mono = false, divider = true)
                            PeerInfoRow(label = "Paired", value = pairedLabel, mono = false, divider = true)
                            HorizontalDivider(color = colors.surface, thickness = 1.dp)
                            Row(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .padding(horizontal = 14.dp, vertical = 10.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.SpaceBetween,
                            ) {
                                Text("Device ID", style = MaterialTheme.typography.bodySmall, color = colors.onSurfaceVariant)
                                Row(
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                                ) {
                                    Text(
                                        text = peer.shortId,
                                        fontFamily = DmMonoFamily,
                                        fontSize = 12.sp,
                                        fontWeight = FontWeight.Medium,
                                        color = colors.onSurface,
                                    )
                                    Surface(
                                        onClick = { onCopyText(peer.id, "device ID") },
                                        shape = CircleShape,
                                        color = colors.surfaceContainerHigh,
                                    ) {
                                        Icon(
                                            imageVector = Icons.Rounded.ContentCopy,
                                            contentDescription = "Copy device ID",
                                            tint = colors.primary,
                                            modifier = Modifier
                                                .padding(6.dp)
                                                .size(13.dp),
                                        )
                                    }
                                }
                            }
                        }
                    }
                }
            }
        },
        confirmButton = {
            Button(
                onClick = onDismiss,
                modifier = Modifier.height(40.dp),
                shape = CircleShape,
            ) {
                Text("Done", fontWeight = FontWeight.Bold)
            }
        },
        dismissButton = {
            if (peer != null) {
                TextButton(
                    onClick = { onUnpair(peer.id) },
                    colors = ButtonDefaults.textButtonColors(contentColor = colors.error),
                ) {
                    Icon(Icons.Rounded.LinkOff, null, Modifier.size(16.dp))
                    Spacer(Modifier.width(4.dp))
                    Text("Unpair", fontWeight = FontWeight.Bold)
                }
            }
        },
    )
}

@Composable
private fun PeerInfoRow(
    label: String,
    value: String,
    mono: Boolean,
    divider: Boolean,
) {
    val colors = MaterialTheme.colorScheme
    if (divider) {
        HorizontalDivider(color = colors.surface, thickness = 1.dp)
    }
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 14.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.SpaceBetween,
    ) {
        Text(label, style = MaterialTheme.typography.bodySmall, color = colors.onSurfaceVariant)
        Text(
            text = value,
            fontFamily = if (mono) DmMonoFamily else null,
            style = MaterialTheme.typography.bodySmall,
            fontWeight = FontWeight.Medium,
            color = colors.onSurface,
        )
    }
}

@Composable
private fun ScanQrDialog(
    state: AeroNoteUiState,
    onDismiss: () -> Unit,
    onPairQr: (uri: String) -> Unit,
    onClearError: () -> Unit,
) {
    val colors = MaterialTheme.colorScheme
    val haptics = rememberOrbitHaptics()
    var qrUriDraft by remember { mutableStateOf("") }
    var scannedOnce by remember { mutableStateOf(false) }

    AlertDialog(
        onDismissRequest = onDismiss,
        shape = RoundedCornerShape(28.dp),
        title = { Text("Scan QR Code") },
        text = {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .verticalScroll(rememberScrollState()),
                verticalArrangement = Arrangement.spacedBy(12.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
            ) {
                when {
                    state.pairBusy -> {
                        Box(
                            modifier = Modifier
                                .fillMaxWidth()
                                .height(180.dp)
                                .clip(RoundedCornerShape(20.dp))
                                .background(colors.surfaceContainer),
                            contentAlignment = Alignment.Center,
                        ) {
                            Column(
                                horizontalAlignment = Alignment.CenterHorizontally,
                                verticalArrangement = Arrangement.spacedBy(12.dp),
                            ) {
                                CircularProgressIndicator(modifier = Modifier.size(28.dp))
                                Text(
                                    text = "Pairing…",
                                    style = MaterialTheme.typography.bodyMedium,
                                    color = colors.onSurfaceVariant,
                                )
                            }
                        }
                    }
                    !scannedOnce -> {
                        QrCameraScannerView(
                            onQrDetected = { detected ->
                                scannedOnce = true
                                qrUriDraft = detected
                                onPairQr(detected)
                            },
                        )
                    }
                    else -> {
                        FilledTonalButton(
                            onClick = {
                                haptics.tick()
                                scannedOnce = false
                                onClearError()
                            },
                            modifier = Modifier.height(40.dp),
                            shape = CircleShape,
                        ) {
                            Icon(Icons.Outlined.Sync, null, Modifier.size(16.dp))
                            Spacer(Modifier.width(6.dp))
                            Text("Scan again", fontWeight = FontWeight.Bold)
                        }
                    }
                }

                HorizontalDivider()
                OutlinedTextField(
                    value = qrUriDraft,
                    onValueChange = { qrUriDraft = it },
                    singleLine = true,
                    label = { Text("Or paste pairing link") },
                    modifier = Modifier.fillMaxWidth(),
                )

                if (state.pairError != null) {
                    Text(
                        text = state.pairError,
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.error,
                    )
                }
            }
        },
        confirmButton = {
            Button(
                onClick = { onPairQr(qrUriDraft) },
                enabled = !state.pairBusy && qrUriDraft.isNotBlank(),
                modifier = Modifier.height(40.dp),
                shape = CircleShape,
            ) {
                if (state.pairBusy) {
                    CircularProgressIndicator(modifier = Modifier.size(16.dp), strokeWidth = 2.dp)
                } else {
                    Text("Pair", fontWeight = FontWeight.Bold)
                }
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) { Text("Close") }
        },
    )
}

@Composable
private fun PairWithPeerDialog(
    state: AeroNoteUiState,
    dialog: ActiveDialog.PairWithPeer,
    onDismiss: () -> Unit,
    onPairPin: (peerId: String, pin: String) -> Unit,
) {
    val colors = MaterialTheme.colorScheme
    var pinDraft by remember(dialog.peerId) { mutableStateOf("") }

    AlertDialog(
        onDismissRequest = onDismiss,
        shape = RoundedCornerShape(28.dp),
        title = { Text("Pair with ${dialog.peerName}") },
        text = {
            Column(
                modifier = Modifier.fillMaxWidth(),
                verticalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Text(
                    text = dialog.shortId,
                    fontFamily = DmMonoFamily,
                    fontSize = 12.sp,
                    color = colors.primary,
                )
                Text(
                    text = "Open Pair device on ${dialog.peerName} and enter the 6-digit code shown below the QR.",
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.onSurfaceVariant,
                )
                OutlinedTextField(
                    value = pinDraft,
                    onValueChange = { input ->
                        pinDraft = input.filter { it.isDigit() }.take(6)
                    },
                    singleLine = true,
                    label = { Text("6-digit code") },
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
                    modifier = Modifier.fillMaxWidth(),
                )
                if (state.pairError != null) {
                    Text(
                        text = state.pairError,
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.error,
                    )
                }
            }
        },
        confirmButton = {
            Button(
                onClick = { onPairPin(dialog.peerId, pinDraft) },
                enabled = !state.pairBusy && pinDraft.length == 6,
                modifier = Modifier.height(40.dp),
                shape = CircleShape,
            ) {
                if (state.pairBusy) {
                    CircularProgressIndicator(modifier = Modifier.size(16.dp), strokeWidth = 2.dp)
                } else {
                    Text("Pair", fontWeight = FontWeight.Bold)
                }
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) { Text("Cancel") }
        },
    )
}
