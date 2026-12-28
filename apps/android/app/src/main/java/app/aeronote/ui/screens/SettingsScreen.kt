package app.aeronote.ui.screens

import android.content.Intent
import android.net.Uri
import android.os.Build
import android.provider.Settings
import androidx.compose.ui.platform.LocalContext
import androidx.compose.foundation.background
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
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.systemBarsIgnoringVisibility
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.outlined.Edit
import androidx.compose.material.icons.outlined.Lock
import androidx.compose.material.icons.outlined.Refresh
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import app.aeronote.ui.icons.DarkMode
import app.aeronote.ui.icons.Fingerprint
import app.aeronote.ui.icons.Folder
import app.aeronote.ui.icons.LightMode
import app.aeronote.ui.icons.Palette
import app.aeronote.ui.icons.PhoneAndroid
import app.aeronote.ui.icons.Schedule
import app.aeronote.ui.icons.Sync
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import app.aeronote.BuildConfig
import app.aeronote.ui.state.AppUpdate
import app.aeronote.ui.state.installerIntent
import app.aeronote.ui.state.AeroNoteUiState
import app.aeronote.ui.theme.LocalOrbitColors

enum class SegmentPosition {
    Single,
    Top,
    Middle,
    Bottom,
}

fun segmentPositionFor(index: Int, count: Int): SegmentPosition = when {
    count <= 1 -> SegmentPosition.Single
    index == 0 -> SegmentPosition.Top
    index == count - 1 -> SegmentPosition.Bottom
    else -> SegmentPosition.Middle
}

@Composable
fun ExpressiveSettingsSection(
    title: String,
    content: @Composable () -> Unit,
) {
    Column(
        modifier = Modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Text(
            text = title,
            style = MaterialTheme.typography.titleSmall,
            fontWeight = FontWeight.Bold,
            color = MaterialTheme.colorScheme.primary,
            modifier = Modifier.padding(start = 14.dp),
        )
        Column(
            modifier = Modifier.fillMaxWidth(),
            verticalArrangement = Arrangement.spacedBy(3.dp),
        ) {
            content()
        }
    }
}

@Composable
fun ExpressiveSegmentRow(
    position: SegmentPosition,
    icon: ImageVector?,
    title: String,
    subtitle: String? = null,
    onlineDot: Boolean = false,
    onClick: (() -> Unit)? = null,
    trailing: (@Composable () -> Unit)? = null,
) {
    val colors = MaterialTheme.colorScheme
    val orbit = LocalOrbitColors.current
    val shape = when (position) {
        SegmentPosition.Single -> RoundedCornerShape(24.dp)
        SegmentPosition.Top -> RoundedCornerShape(topStart = 24.dp, topEnd = 24.dp, bottomStart = 6.dp, bottomEnd = 6.dp)
        SegmentPosition.Middle -> RoundedCornerShape(6.dp)
        SegmentPosition.Bottom -> RoundedCornerShape(topStart = 6.dp, topEnd = 6.dp, bottomStart = 24.dp, bottomEnd = 24.dp)
    }

    Surface(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = 72.dp)
            .clip(shape)
            .let { if (onClick != null) it.clickable(onClick = onClick) else it },
        shape = shape,
        color = colors.surfaceContainer,
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp, vertical = 14.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            if (icon != null) {
                Icon(
                    imageVector = icon,
                    contentDescription = null,
                    tint = colors.onSurfaceVariant,
                    modifier = Modifier.size(23.dp),
                )
            }
            Column(
                modifier = Modifier.weight(1f),
                verticalArrangement = Arrangement.spacedBy(3.dp),
            ) {
                Text(
                    text = title,
                    style = MaterialTheme.typography.titleSmall,
                    fontWeight = FontWeight.SemiBold,
                    color = colors.onSurface,
                )
                if (!subtitle.isNullOrBlank()) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        if (onlineDot) {
                            Box(
                                modifier = Modifier
                                    .size(7.dp)
                                    .clip(CircleShape)
                                    .background(orbit.positive),
                            )
                        }
                        Text(
                            text = subtitle,
                            style = MaterialTheme.typography.bodyMedium,
                            color = colors.onSurfaceVariant,
                            maxLines = 2,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                }
            }
            if (trailing != null) {
                trailing()
            }
        }
    }
}

@Composable
fun SettingsScreen(
    preferences: app.aeronote.ui.state.AeroNoteViewModel,
    state: AeroNoteUiState,
    onBack: () -> Unit,
    onToggleDynamicColor: (Boolean) -> Unit,
    onToggleDarkMode: (Boolean) -> Unit,
    onRebuildIndex: () -> Unit,
    onOpenChangePin: () -> Unit,
    onOpenVaultSetup: () -> Unit,
    onToggleBiometric: (Boolean) -> Unit,
    onOpenAutoLockPicker: () -> Unit,
    onOpenEditDeviceName: () -> Unit,
    onToggleAutoSync: (Boolean) -> Unit,
) {
    val colors = MaterialTheme.colorScheme
    val context = LocalContext.current
    val supportsDynamicColor = Build.VERSION.SDK_INT >= Build.VERSION_CODES.S
    val autoLockMins = state.settings?.autoLockMinutes?.toInt() ?: 5
    val autoSync = state.settings?.autoSyncWifi ?: true
    val vaultPath = state.settings?.vaultPath ?: "files/AeroNote"
    val deviceName = state.localDevice?.deviceName ?: "AeroNote"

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
                text = "Settings",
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
            // 1. Appearance
            ExpressiveSettingsSection(title = "Appearance") {
                ExpressiveSegmentRow(
                    position = if (supportsDynamicColor) SegmentPosition.Top else SegmentPosition.Single,
                    icon = if (state.isDark) Icons.Outlined.DarkMode else Icons.Outlined.LightMode,
                    title = "Dark mode",
                    subtitle = "Use a dark color scheme.",
                    trailing = {
                        Switch(
                            checked = state.isDark,
                            onCheckedChange = onToggleDarkMode,
                        )
                    },
                )
                if (supportsDynamicColor) {
                    ExpressiveSegmentRow(
                        position = SegmentPosition.Bottom,
                        icon = Icons.Outlined.Palette,
                        title = "Material You",
                        subtitle = "Match your wallpaper colors.",
                        trailing = {
                            Switch(
                                checked = state.androidPrefs.dynamicColor,
                                onCheckedChange = onToggleDynamicColor,
                            )
                        },
                    )
                }
            }

            NotePreferences(state, preferences)

            // 2. Storage
            ExpressiveSettingsSection(title = "Storage") {
                ExpressiveSegmentRow(
                    position = SegmentPosition.Top,
                    icon = Icons.Outlined.Folder,
                    title = "Notes folder",
                    subtitle = vaultPath,
                )
                ExpressiveSegmentRow(
                    position = SegmentPosition.Bottom,
                    icon = Icons.Outlined.Refresh,
                    title = "Search index",
                    subtitle = "Refresh if search results seem out of date.",
                    trailing = {
                        FilledTonalButton(
                            onClick = onRebuildIndex,
                            modifier = Modifier.height(40.dp),
                            shape = CircleShape,
                            contentPadding = PaddingValues(horizontal = 16.dp),
                        ) {
                            Text("Refresh", fontWeight = FontWeight.Bold)
                        }
                    },
                )
            }

            // 3. Private Notes
            ExpressiveSettingsSection(title = "Private Notes") {
                val vaultInit = state.vaultStatus.initialized
                ExpressiveSegmentRow(
                    position = SegmentPosition.Top,
                    icon = Icons.Outlined.Lock,
                    title = if (vaultInit) "Change PIN" else "Set a PIN",
                    subtitle = if (vaultInit) {
                        "Update your 4-digit PIN."
                    } else {
                        "Protect private notes with a 4-digit PIN."
                    },
                    onClick = if (vaultInit) onOpenChangePin else onOpenVaultSetup,
                    trailing = {
                        Icon(
                            imageVector = Icons.AutoMirrored.Rounded.KeyboardArrowRight,
                            contentDescription = null,
                            tint = colors.onSurfaceVariant,
                        )
                    },
                )
                ExpressiveSegmentRow(
                    position = SegmentPosition.Middle,
                    icon = Icons.Outlined.Fingerprint,
                    title = "Biometric unlock",
                    subtitle = when {
                        !state.biometricHardwareAvailable -> "Not available on this device."
                        !state.vaultStatus.unlocked && !state.androidPrefs.biometricEnabled ->
                            "Unlock with your PIN first to turn on."
                        else -> "Unlock private notes with fingerprint or face."
                    },
                    trailing = {
                        Switch(
                            checked = state.androidPrefs.biometricEnabled && state.androidPrefs.hasWrappedDek,
                            enabled = state.biometricHardwareAvailable,
                            onCheckedChange = onToggleBiometric,
                        )
                    },
                )
                ExpressiveSegmentRow(
                    position = SegmentPosition.Bottom,
                    icon = Icons.Outlined.Schedule,
                    title = "Auto-lock",
                    subtitle = "Lock private notes automatically after inactivity.",
                    onClick = onOpenAutoLockPicker,
                    trailing = {
                        Surface(
                            onClick = onOpenAutoLockPicker,
                            shape = CircleShape,
                            color = colors.surfaceContainerHighest,
                        ) {
                            Row(
                                modifier = Modifier.padding(start = 14.dp, end = 10.dp, top = 8.dp, bottom = 8.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(4.dp),
                            ) {
                                Text(
                                    text = "$autoLockMins min",
                                    style = MaterialTheme.typography.labelLarge,
                                    color = colors.onSurface,
                                )
                                Icon(
                                    imageVector = Icons.Rounded.KeyboardArrowDown,
                                    contentDescription = null,
                                    tint = colors.primary,
                                    modifier = Modifier.size(18.dp),
                                )
                            }
                        }
                    },
                )
            }

            // 4. Sync
            ExpressiveSettingsSection(title = "Sync") {
                ExpressiveSegmentRow(
                    position = SegmentPosition.Top,
                    icon = Icons.Outlined.PhoneAndroid,
                    title = "Device name",
                    subtitle = deviceName,
                    onClick = onOpenEditDeviceName,
                    trailing = {
                        Icon(
                            imageVector = Icons.Outlined.Edit,
                            contentDescription = "Edit device name",
                            tint = colors.onSurfaceVariant,
                            modifier = Modifier.size(20.dp),
                        )
                    },
                )
                ExpressiveSegmentRow(
                    position = if (autoSync) SegmentPosition.Middle else SegmentPosition.Bottom,
                    icon = Icons.Outlined.Sync,
                    title = "Auto-sync on local network",
                    subtitle = "Syncs live while open and periodically on Wi-Fi in the background.",
                    trailing = {
                        Switch(
                            checked = autoSync,
                            onCheckedChange = onToggleAutoSync,
                        )
                    },
                )
                if (autoSync) {
                    ExpressiveSegmentRow(
                        position = SegmentPosition.Bottom,
                        icon = Icons.Outlined.Schedule,
                        title = "Background sync reliability",
                        subtitle = if (state.batteryUnrestricted) {
                            "Battery is Unrestricted. Android allows periodic Wi-Fi sync while idle."
                        } else {
                            "Best-effort while idle (Android Doze can delay sync). Tap to set Battery to Unrestricted."
                        },
                        onlineDot = state.batteryUnrestricted,
                        onClick = {
                            runCatching {
                                val intent = Intent(
                                    Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
                                    Uri.fromParts("package", context.packageName, null),
                                )
                                context.startActivity(intent)
                            }
                        },
                        trailing = {
                            Icon(
                                imageVector = Icons.AutoMirrored.Rounded.KeyboardArrowRight,
                                contentDescription = "Open app battery settings",
                                tint = colors.onSurfaceVariant,
                            )
                        },
                    )
                }
            }

            val update = state.appUpdate
            ExpressiveSettingsSection(title = "Updates") {
                ExpressiveSegmentRow(
                    position = SegmentPosition.Top,
                    icon = Icons.Outlined.Refresh,
                    title = "AeroNote v${BuildConfig.VERSION_NAME}",
                    subtitle = update.message,
                    trailing = {
                        update.action?.let { label ->
                            FilledTonalButton(
                                onClick = {
                                    when (update) {
                                        is AppUpdate.Available -> preferences.downloadAndroidUpdate()
                                        is AppUpdate.Ready -> {
                                            if (!update.apk.isFile) {
                                                preferences.checkForUpdates()
                                            } else {
                                                runCatching {
                                                    val intent = installerIntent(context, update.apk)
                                                    if (intent.action == Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES) {
                                                        preferences.showToast("Allow installs from AeroNote, then return and tap Install again")
                                                    }
                                                    context.startActivity(intent)
                                                }
                                                    .onFailure { preferences.showToast("Couldn’t open the Android installer") }
                                            }
                                        }
                                        else -> preferences.checkForUpdates()
                                    }
                                },
                                modifier = Modifier.height(40.dp),
                                shape = CircleShape,
                                contentPadding = PaddingValues(horizontal = 16.dp),
                            ) {
                                Text(label, fontWeight = FontWeight.Bold)
                            }
                        }
                    },
                )
                ExpressiveSegmentRow(
                    position = SegmentPosition.Bottom,
                    icon = Icons.Outlined.Schedule,
                    title = "Automatic checks",
                    subtitle = "Check on launch (up to once a day). Always asks before downloading.",
                    trailing = {
                        Switch(
                            checked = state.androidPrefs.checkForUpdates,
                            onCheckedChange = preferences::setAutomaticChecks,
                        )
                    },
                )
            }

            Spacer(modifier = Modifier.height(24.dp))
        }
    }
}
