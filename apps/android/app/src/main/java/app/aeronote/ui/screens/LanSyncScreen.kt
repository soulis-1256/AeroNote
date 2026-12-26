package app.aeronote.ui.screens

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.systemBarsIgnoringVisibility
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.outlined.Info
import app.aeronote.ui.icons.Computer
import app.aeronote.ui.icons.ContentCopy
import app.aeronote.ui.icons.LinkOff
import app.aeronote.ui.icons.PhoneAndroid
import app.aeronote.ui.icons.QrCode2
import app.aeronote.ui.icons.QrCodeScanner
import app.aeronote.ui.icons.Sync
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import app.aeronote.ffi.FfiDeviceKind
import app.aeronote.ffi.FfiPeerInfo
import app.aeronote.ffi.FfiSyncState
import app.aeronote.ui.components.MorphDirection
import app.aeronote.ui.components.MorphSplitMenuItem
import app.aeronote.ui.components.MorphingSplitButton
import app.aeronote.ui.components.WavySyncBar
import app.aeronote.ui.components.rememberOrbitHaptics
import app.aeronote.ui.state.AeroNoteUiState
import app.aeronote.ui.state.formatRelativeTime
import app.aeronote.ui.theme.DmMonoFamily
import app.aeronote.ui.theme.LocalOrbitColors

@Composable
fun LanSyncScreen(
    state: AeroNoteUiState,
    onBack: () -> Unit,
    onToggleLanSync: (Boolean) -> Unit,
    onCopyPeerId: (String) -> Unit,
    onOpenShowPairing: () -> Unit,
    onOpenScanQr: () -> Unit,
    onOpenPairWithPeer: (peerId: String, peerName: String, shortId: String) -> Unit,
    onOpenPeerInfo: (peerId: String) -> Unit,
    onSyncAll: () -> Unit,
    onSyncPeer: (String) -> Unit,
    onUnpairPeer: (String) -> Unit,
) {
    val colors = MaterialTheme.colorScheme
    val orbit = LocalOrbitColors.current
    val discovered = state.peers.filter { !it.paired }
    val paired = state.peers.filter { it.paired }
    val isSyncing = state.syncState is FfiSyncState.Syncing

    Column(
        modifier = Modifier
            .fillMaxSize()
            .background(colors.surface)
            .windowInsetsPadding(WindowInsets.systemBarsIgnoringVisibility),
    ) {
        // Expressive pageBar
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .height(68.dp)
                .padding(horizontal = 16.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            CircleActionButton(
                icon = Icons.AutoMirrored.Rounded.ArrowBack,
                contentDescription = "Back",
                containerColor = colors.surfaceContainer,
                contentColor = colors.onSurface,
                onClick = onBack,
            )
            Text(
                text = "Local Sync",
                style = MaterialTheme.typography.titleLarge,
                color = colors.onSurface,
            )
        }

        Column(
            modifier = Modifier
                .weight(1f)
                .fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 16.dp, vertical = 8.dp),
            verticalArrangement = Arrangement.spacedBy(20.dp),
        ) {
            // 1. Calm Local Device Control Card (keeps visual emphasis on Paired Devices below)
            Surface(
                modifier = Modifier.fillMaxWidth(),
                shape = RoundedCornerShape(24.dp),
                color = colors.surfaceContainer,
                border = BorderStroke(1.dp, colors.outlineVariant.copy(alpha = 0.65f)),
            ) {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(18.dp),
                    verticalArrangement = Arrangement.spacedBy(14.dp),
                ) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        Box(
                            modifier = Modifier
                                .size(44.dp)
                                .clip(RoundedCornerShape(15.dp))
                                .background(
                                    if (state.syncRunning) colors.primaryContainer else colors.surfaceContainerHigh,
                                ),
                            contentAlignment = Alignment.Center,
                        ) {
                            Icon(
                                imageVector = Icons.Outlined.PhoneAndroid,
                                contentDescription = null,
                                tint = if (state.syncRunning) colors.primary else colors.onSurfaceVariant,
                                modifier = Modifier.size(22.dp),
                            )
                        }
                        Column(
                            modifier = Modifier.weight(1f),
                            verticalArrangement = Arrangement.spacedBy(3.dp),
                        ) {
                            Row(
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(8.dp),
                            ) {
                                Text(
                                    text = state.localDevice?.deviceName ?: "AeroNote",
                                    style = MaterialTheme.typography.titleMedium,
                                    fontWeight = FontWeight.SemiBold,
                                    color = colors.onSurface,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                    modifier = Modifier.weight(1f, fill = false),
                                )
                                val fullId = state.localDevice?.peerId.orEmpty()
                                val shortId = state.localDevice?.shortPeerId ?: ""
                                if (shortId.isNotEmpty()) {
                                    Surface(
                                        modifier = Modifier
                                            .clip(CircleShape)
                                            .clickable(enabled = fullId.isNotEmpty()) { onCopyPeerId(fullId) },
                                        shape = CircleShape,
                                        color = colors.surfaceContainerHigh,
                                    ) {
                                        Row(
                                            modifier = Modifier.padding(horizontal = 8.dp, vertical = 3.dp),
                                            verticalAlignment = Alignment.CenterVertically,
                                            horizontalArrangement = Arrangement.spacedBy(4.dp),
                                        ) {
                                            Text(
                                                text = shortId,
                                                fontFamily = DmMonoFamily,
                                                fontSize = 11.sp,
                                                color = colors.onSurfaceVariant,
                                            )
                                            Icon(
                                                imageVector = Icons.Rounded.ContentCopy,
                                                contentDescription = "Copy device ID",
                                                tint = colors.onSurfaceVariant,
                                                modifier = Modifier.size(11.dp),
                                            )
                                        }
                                    }
                                }
                            }
                            val localIp = state.localDevice?.localIp
                            val statusLine = when (val st = state.syncState) {
                                is FfiSyncState.Syncing -> st.peerName?.let { "Syncing with $it…" } ?: "Syncing…"
                                is FfiSyncState.Error -> "Couldn't sync: ${st.message}"
                                FfiSyncState.Idle, is FfiSyncState.Completed -> if (state.syncRunning) {
                                    if (localIp != null) "Ready · $localIp" else "Ready on local network"
                                } else {
                                    "Local sync is off"
                                }
                            }
                            Row(
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(6.dp),
                            ) {
                                Box(
                                    modifier = Modifier
                                        .size(8.dp)
                                        .clip(CircleShape)
                                        .background(if (state.syncRunning) orbit.positive else colors.outline),
                                )
                                Text(
                                    text = statusLine,
                                    style = MaterialTheme.typography.bodySmall,
                                    color = colors.onSurfaceVariant,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                )
                            }
                        }
                        Switch(
                            checked = state.syncRunning,
                            onCheckedChange = onToggleLanSync,
                        )
                    }

                    if (isSyncing) {
                        WavySyncBar(color = colors.primary)
                    }

                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(10.dp),
                    ) {
                        Button(
                            onClick = onOpenScanQr,
                            modifier = Modifier
                                .weight(1f)
                                .height(44.dp),
                            shape = CircleShape,
                            contentPadding = PaddingValues(horizontal = 14.dp),
                        ) {
                            Icon(Icons.Outlined.QrCodeScanner, contentDescription = null, modifier = Modifier.size(18.dp))
                            Spacer(modifier = Modifier.width(6.dp))
                            Text("Scan QR", fontWeight = FontWeight.Bold, maxLines = 1)
                        }
                        FilledTonalButton(
                            onClick = onOpenShowPairing,
                            modifier = Modifier
                                .weight(1f)
                                .height(44.dp),
                            shape = CircleShape,
                            contentPadding = PaddingValues(horizontal = 14.dp),
                        ) {
                            Icon(Icons.Outlined.QrCode2, contentDescription = null, modifier = Modifier.size(18.dp))
                            Spacer(modifier = Modifier.width(6.dp))
                            Text("Pair device", fontWeight = FontWeight.Bold, maxLines = 1)
                        }
                    }
                }
            }

            // 2. Hero Paired Devices section (visually elevated above ambient Nearby devices!)
            Column(
                modifier = Modifier.fillMaxWidth(),
                verticalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(start = 10.dp, end = 4.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    Text(
                        text = "Paired devices",
                        style = MaterialTheme.typography.titleSmall,
                        fontWeight = FontWeight.Bold,
                        color = colors.primary,
                    )
                    if (paired.isNotEmpty()) {
                        FilledTonalButton(
                            onClick = onSyncAll,
                            enabled = !isSyncing,
                            modifier = Modifier.height(34.dp),
                            shape = CircleShape,
                            contentPadding = PaddingValues(horizontal = 14.dp),
                        ) {
                            Icon(Icons.Outlined.Sync, contentDescription = null, modifier = Modifier.size(15.dp))
                            Spacer(modifier = Modifier.width(6.dp))
                            Text(
                                text = "Sync all",
                                style = MaterialTheme.typography.labelMedium,
                                fontWeight = FontWeight.Bold,
                            )
                        }
                    }
                }
                if (paired.isEmpty()) {
                    Surface(
                        modifier = Modifier.fillMaxWidth(),
                        shape = RoundedCornerShape(22.dp),
                        color = colors.surfaceContainer,
                    ) {
                        Text(
                            text = "No paired devices yet. Scan a QR code or tap Pair device above to connect another device on the same network.",
                            style = MaterialTheme.typography.bodyMedium,
                            color = colors.onSurfaceVariant,
                            modifier = Modifier.padding(16.dp),
                        )
                    }
                } else {
                    Column(
                        modifier = Modifier.fillMaxWidth(),
                        verticalArrangement = Arrangement.spacedBy(10.dp),
                    ) {
                        paired.forEach { peer ->
                            PairedPeerCard(
                                peer = peer,
                                isSyncing = isSyncing,
                                onSync = { onSyncPeer(peer.id) },
                                onInfo = { onOpenPeerInfo(peer.id) },
                                onUnpair = { onUnpairPeer(peer.id) },
                            )
                        }
                    }
                }
            }

            // 4. Quiet ambient Nearby on your network section (lightweight outlined rows, clearly secondary)
            Column(
                modifier = Modifier.fillMaxWidth(),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Text(
                    text = "Nearby on your network",
                    style = MaterialTheme.typography.titleSmall,
                    fontWeight = FontWeight.Bold,
                    color = colors.primary,
                    modifier = Modifier.padding(start = 10.dp),
                )
                Surface(
                    modifier = Modifier.fillMaxWidth(),
                    shape = RoundedCornerShape(20.dp),
                    color = colors.surface,
                    border = BorderStroke(1.dp, colors.outlineVariant),
                ) {
                    if (discovered.isEmpty()) {
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .padding(16.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(12.dp),
                        ) {
                            Icon(
                                imageVector = Icons.Outlined.Sync,
                                contentDescription = null,
                                tint = colors.onSurfaceVariant,
                                modifier = Modifier.size(20.dp),
                            )
                            Text(
                                text = if (state.syncRunning) {
                                    "Looking for devices on your local network…"
                                } else {
                                    "Turn on local sync above to find nearby devices."
                                },
                                style = MaterialTheme.typography.bodyMedium,
                                color = colors.onSurfaceVariant,
                            )
                        }
                    } else {
                        Column(modifier = Modifier.fillMaxWidth()) {
                            discovered.forEachIndexed { idx, peer ->
                                if (idx > 0) {
                                    Box(
                                        modifier = Modifier
                                            .fillMaxWidth()
                                            .height(1.dp)
                                            .background(colors.outlineVariant),
                                    )
                                }
                                Row(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .padding(horizontal = 14.dp, vertical = 12.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                                ) {
                                    Icon(
                                        imageVector = if (peer.deviceKind == FfiDeviceKind.MOBILE) {
                                            Icons.Outlined.PhoneAndroid
                                        } else {
                                            Icons.Outlined.Computer
                                        },
                                        contentDescription = null,
                                        tint = colors.onSurfaceVariant,
                                        modifier = Modifier.size(20.dp),
                                    )
                                    Column(
                                        modifier = Modifier.weight(1f),
                                        verticalArrangement = Arrangement.spacedBy(2.dp),
                                    ) {
                                        Text(
                                            text = peer.name,
                                            style = MaterialTheme.typography.bodyLarge,
                                            fontWeight = FontWeight.Medium,
                                            color = colors.onSurface,
                                            maxLines = 1,
                                            overflow = TextOverflow.Ellipsis,
                                        )
                                        val subMeta = peer.localIp?.let { "$it · ${peer.shortId}" } ?: peer.shortId
                                        Text(
                                            text = subMeta,
                                            fontFamily = DmMonoFamily,
                                            fontSize = 11.5.sp,
                                            color = colors.onSurfaceVariant,
                                            maxLines = 1,
                                            overflow = TextOverflow.Ellipsis,
                                        )
                                    }
                                    FilledTonalButton(
                                        onClick = { onOpenPairWithPeer(peer.id, peer.name, peer.shortId) },
                                        modifier = Modifier.height(36.dp),
                                        shape = CircleShape,
                                        contentPadding = PaddingValues(horizontal = 16.dp),
                                    ) {
                                        Text("Pair", fontWeight = FontWeight.Bold)
                                    }
                                }
                            }
                        }
                    }
                }
            }

            Spacer(modifier = Modifier.height(24.dp))
        }
    }
}

@Composable
private fun PairedPeerCard(
    peer: FfiPeerInfo,
    isSyncing: Boolean,
    onSync: () -> Unit,
    onInfo: () -> Unit,
    onUnpair: () -> Unit,
) {
    val colors = MaterialTheme.colorScheme
    val orbit = LocalOrbitColors.current
    val haptics = rememberOrbitHaptics()
    val unpairTint = if (orbit.isDark) androidx.compose.ui.graphics.Color(0xFF7D1A1A) else androidx.compose.ui.graphics.Color(0xFFFFD6D1)
    var menuExpanded by remember { mutableStateOf(false) }

    val syncRel = peer.lastSyncedAtEpochMs?.let {
        val rel = formatRelativeTime(it)
        if (rel == "Just now") "Last synced just now" else "Last synced $rel ago"
    }
    val statusText = if (peer.online) {
        when {
            peer.localIp != null && syncRel != null -> "${peer.localIp} · $syncRel"
            peer.localIp != null -> "Online · ${peer.localIp}"
            syncRel != null -> "Online · $syncRel"
            else -> "Online · Ready to sync"
        }
    } else {
        if (syncRel != null) "Offline · $syncRel" else "Offline"
    }

    val cardBg = if (peer.online) colors.primaryContainer else colors.surfaceContainerHigh
    val cardBorder = if (peer.online) {
        BorderStroke(1.dp, colors.primary.copy(alpha = 0.28f))
    } else {
        BorderStroke(1.dp, colors.outlineVariant.copy(alpha = 0.65f))
    }

    Surface(
        modifier = Modifier.fillMaxWidth(),
        shape = RoundedCornerShape(22.dp),
        color = cardBg,
        border = cardBorder,
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 14.dp, vertical = 14.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Box(modifier = Modifier.size(42.dp)) {
                Box(
                    modifier = Modifier
                        .matchParentSize()
                        .clip(RoundedCornerShape(14.dp))
                        .background(if (peer.online) colors.surface else colors.surfaceContainerHighest),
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
                        modifier = Modifier.size(20.dp),
                    )
                }
                Box(
                    modifier = Modifier
                        .align(Alignment.BottomEnd)
                        .size(12.dp)
                        .clip(CircleShape)
                        .background(if (peer.online) orbit.positive else colors.outline)
                        .border(2.dp, cardBg, CircleShape),
                )
            }

            Column(
                modifier = Modifier.weight(1f),
                verticalArrangement = Arrangement.spacedBy(2.dp),
            ) {
                Text(
                    text = peer.name,
                    style = MaterialTheme.typography.titleSmall,
                    fontWeight = FontWeight.SemiBold,
                    color = colors.onSurface,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                Text(
                    text = statusText,
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }

            MorphingSplitButton(
                primaryLabel = "Sync",
                items = listOf(
                    MorphSplitMenuItem(
                        icon = Icons.Outlined.Info,
                        label = "Device info",
                        onClick = {
                            menuExpanded = false
                            onInfo()
                        },
                    ),
                    MorphSplitMenuItem(
                        icon = Icons.Rounded.LinkOff,
                        label = "Unpair",
                        tint = unpairTint,
                        onClick = {
                            menuExpanded = false
                            onUnpair()
                        },
                    ),
                ),
                expanded = menuExpanded,
                onPrimaryClick = onSync,
                onToggleMenu = { haptics.tick(); menuExpanded = !menuExpanded },
                onDismiss = { menuExpanded = false },
                direction = MorphDirection.Down,
                enabled = !isSyncing,
                height = 40.dp,
                toggleContentDescription = "Device options",
            )
        }
    }
}
