package app.aeronote.ui.screens

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import app.aeronote.ui.icons.DeleteForever
import app.aeronote.ui.icons.DeleteOutline
import app.aeronote.ui.icons.Language
import app.aeronote.ui.icons.Restore
import app.aeronote.ui.icons.Schedule
import app.aeronote.ui.icons.Visibility
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import app.aeronote.ui.components.rememberOrbitHaptics
import app.aeronote.ui.state.AeroNoteUiState
import app.aeronote.ui.state.AeroNoteViewModel

internal fun formatTrashRemaining(deletedMs: Long, trashDays: UInt, nowMs: Long = System.currentTimeMillis()): String? {
    if (trashDays == 0u) return null
    val days = trashDays.toLong().coerceAtMost(36_500L)
    val expiresMs = deletedMs + days * 86_400_000L
    val remMs = expiresMs - nowMs
    val remHours = remMs / 3_600_000L
    return when {
        remMs <= 0L || remHours <= 0L -> "< 1 hour left"
        remHours >= 48L -> "${remHours / 24L} days left"
        remHours >= 24L -> "1 day left"
        remHours == 1L -> "1 hour left"
        else -> "$remHours hours left"
    }
}

@Composable
internal fun NotePreferences(state: AeroNoteUiState, model: AeroNoteViewModel) {
    val haptics = rememberOrbitHaptics()
    var panel by remember { mutableStateOf("") }
    var deleting by remember { mutableStateOf(emptyList<String>()) }
    val settings = state.settings ?: return
    val entries = state.trash.filter { !it.`private` || state.vaultStatus.unlocked }
    fun retention(n: UInt) = if (n == 0u) "Never" else "$n days"
    ExpressiveSettingsSection("Notes") {
        ExpressiveSegmentRow(SegmentPosition.Top, Icons.Outlined.Visibility, "Open in preview",
            "New notes always open in edit mode.", trailing = {
                Switch(settings.previewOnOpen, { haptics.toggle(it); model.setPreviewDefault(it) })
            })
        ExpressiveSegmentRow(SegmentPosition.Middle, Icons.Outlined.DeleteOutline, "Trash",
            "Restore or permanently delete notes.", onClick = { haptics.tick(); model.refreshTrash(); panel = "Trash" })
        ExpressiveSegmentRow(SegmentPosition.Bottom, Icons.Outlined.Schedule, "Empty trash after",
            retention(settings.trashDays), onClick = { haptics.tick(); panel = "Retention" })
    }
    val peers = state.peers.filter { it.paired }
    if (peers.isNotEmpty()) ExpressiveSettingsSection("Remote sync") {
        peers.forEachIndexed { index, peer ->
            ExpressiveSegmentRow(segmentPositionFor(index, peers.size), Icons.Outlined.Language, peer.name,
                settings.remoteAddresses[peer.id] ?: "Local network only", onClick = { haptics.tick(); panel = peer.id })
        }
    }
    when (panel) {
        "" -> Unit
        "Retention" -> AlertDialog(onDismissRequest = { panel = "" },
            title = { Text("Empty trash after") },
            text = { Column {
                Text("Older notes will be deleted immediately.")
                listOf(7u, 14u, 30u, 60u, 90u, 0u).forEach { n ->
                    TextButton(onClick = { haptics.tick(); model.setRetention(n); panel = "" }) { Text(retention(n)) }
                }
            } }, confirmButton = {})
        "Trash" -> AlertDialog(onDismissRequest = { panel = "" },
            title = { Text("Trash") },
            text = {
                if (entries.isEmpty()) Text("No deleted notes. Unlock to see private notes.")
                else LazyColumn(Modifier.heightIn(max = 400.dp)) {
                    items(entries, key = { it.key }) { note ->
                        Row(verticalAlignment = Alignment.CenterVertically) {
                            Column(Modifier.weight(1f)) {
                                Text(note.title.ifBlank { "Untitled" }, maxLines = 1, overflow = TextOverflow.Ellipsis)
                                formatTrashRemaining(note.deletedMs, settings.trashDays)?.let { remaining ->
                                    Text(
                                        remaining,
                                        style = MaterialTheme.typography.labelSmall,
                                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                                    )
                                }
                            }
                            IconButton({ haptics.confirm(); model.restoreTrash(note.key) }) { Icon(Icons.Outlined.Restore, "Restore") }
                            IconButton({ haptics.tick(); deleting = listOf(note.key) }) { Icon(Icons.Outlined.DeleteForever, "Delete forever") }
                        }
                    }
                }
            }, confirmButton = { TextButton({ panel = "" }) { Text("Close") } },
            dismissButton = { if (entries.isNotEmpty()) TextButton({ haptics.tick(); deleting = entries.map { it.key } }) { Text("Empty visible trash") } })
        else -> {
            var route by remember(panel) { mutableStateOf(settings.remoteAddresses[panel].orEmpty()) }
            AlertDialog(onDismissRequest = { panel = "" }, title = { Text("Remote address") },
                text = { OutlinedTextField(route, { route = it }, singleLine = true,
                    label = { Text("Tailscale IP or hostname") },
                    supportingText = { Text("Optional port, e.g. desktop:42771. Clear for LAN only.") }) },
                confirmButton = { TextButton({ haptics.confirm(); model.setRemote(panel, route); panel = "" }) { Text("Save") } },
                dismissButton = { TextButton({ panel = "" }) { Text("Cancel") } })
        }
    }
    if (deleting.isNotEmpty()) AlertDialog(onDismissRequest = { deleting = emptyList() },
        title = { Text("Delete permanently?") }, text = { Text("This cannot be undone.") },
        confirmButton = { TextButton({ haptics.confirm(); model.purgeTrash(deleting); deleting = emptyList() }) { Text("Delete") } },
        dismissButton = { TextButton({ deleting = emptyList() }) { Text("Cancel") } })
}
