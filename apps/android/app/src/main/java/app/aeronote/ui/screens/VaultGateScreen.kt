package app.aeronote.ui.screens

import androidx.compose.animation.core.animateDpAsState
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsPressedAsState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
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
import androidx.compose.material.icons.automirrored.rounded.ArrowForward
import androidx.compose.material.icons.outlined.Lock
import androidx.compose.material.icons.rounded.Check
import app.aeronote.ui.icons.Backspace
import app.aeronote.ui.icons.Fingerprint
import app.aeronote.ui.icons.LockOpen
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import app.aeronote.ui.components.rememberOrbitHaptics
import app.aeronote.ui.state.AeroNoteUiState
import app.aeronote.ui.state.VaultGateMode
import app.aeronote.ui.theme.SpaceGroteskFamily

@Composable
fun VaultGateScreen(
    state: AeroNoteUiState,
    onBack: () -> Unit,
    onPushDigit: (Char) -> Unit,
    onBackspace: () -> Unit,
    onSubmit: () -> Unit,
    onBiometricUnlock: () -> Unit,
) {
    val colors = MaterialTheme.colorScheme
    val haptics = rememberOrbitHaptics()
    val mode = state.vaultGateMode
    LaunchedEffect(state.vaultError) {
        if (state.vaultError != null) haptics.reject()
    }
    val initialized = state.vaultStatus.initialized
    val confirming = mode == VaultGateMode.UnlockOrSetup && state.vaultSetupConfirming
    val enteredLen = if (confirming) state.vaultPinConfirm.length else state.vaultPinDraft.length
    val canSubmit = enteredLen == 4 && !state.vaultBusy
    val showBiometric = mode == VaultGateMode.UnlockOrSetup && initialized && state.biometricHardwareAvailable
    val biometricReady = state.androidPrefs.biometricEnabled && state.androidPrefs.hasWrappedDek

    val topTitle = when (mode) {
        VaultGateMode.UnlockOrSetup -> "PIN"
        VaultGateMode.ChangePinCurrent,
        VaultGateMode.ChangePinNew,
        VaultGateMode.ChangePinConfirm,
        -> "Change PIN"
    }
    val heading = when (mode) {
        VaultGateMode.ChangePinCurrent -> "Current PIN"
        VaultGateMode.ChangePinNew -> "New PIN"
        VaultGateMode.ChangePinConfirm -> "Confirm new PIN"
        VaultGateMode.UnlockOrSetup -> when {
            initialized -> "Enter PIN"
            confirming -> "Confirm PIN"
            else -> "Set a PIN"
        }
    }
    val subtitle = when (mode) {
        VaultGateMode.ChangePinCurrent -> "Enter your current 4-digit PIN."
        VaultGateMode.ChangePinNew -> "Choose a new 4-digit PIN."
        VaultGateMode.ChangePinConfirm -> "Re-enter your new 4-digit PIN."
        VaultGateMode.UnlockOrSetup -> when {
            initialized -> "Enter your 4-digit PIN to unlock."
            confirming -> "Re-enter the same 4 digits."
            else -> "Choose a 4-digit PIN to protect locked notes."
        }
    }
    val ctaLabel = when (mode) {
        VaultGateMode.ChangePinCurrent -> "Continue"
        VaultGateMode.ChangePinNew -> "Continue"
        VaultGateMode.ChangePinConfirm -> "Update PIN"
        VaultGateMode.UnlockOrSetup -> when {
            initialized -> "Unlock"
            confirming -> "Save PIN"
            else -> "Continue"
        }
    }
    val ctaIcon = when (mode) {
        VaultGateMode.ChangePinCurrent, VaultGateMode.ChangePinNew -> Icons.AutoMirrored.Rounded.ArrowForward
        VaultGateMode.ChangePinConfirm -> Icons.Rounded.Check
        VaultGateMode.UnlockOrSetup -> when {
            initialized -> Icons.Outlined.LockOpen
            confirming -> Icons.Outlined.Lock
            else -> Icons.AutoMirrored.Rounded.ArrowForward
        }
    }

    Column(
        modifier = Modifier
            .fillMaxSize()
            .background(colors.surface)
            .windowInsetsPadding(WindowInsets.systemBarsIgnoringVisibility),
    ) {
        // Top pageBar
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
                text = topTitle,
                style = MaterialTheme.typography.titleLarge,
                color = colors.onSurface,
            )
        }

        Column(
            modifier = Modifier
                .weight(1f)
                .fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 24.dp, vertical = 12.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(18.dp),
        ) {
            Spacer(modifier = Modifier.height(6.dp))

            // 96dp rounded-32dp expressive lock/unlock badge
            Box(
                modifier = Modifier
                    .size(96.dp)
                    .clip(RoundedCornerShape(32.dp))
                    .background(colors.primaryContainer),
                contentAlignment = Alignment.Center,
            ) {
                Icon(
                    imageVector = if (mode == VaultGateMode.UnlockOrSetup && initialized) {
                        Icons.Outlined.LockOpen
                    } else {
                        Icons.Outlined.Lock
                    },
                    contentDescription = null,
                    tint = colors.onPrimaryContainer,
                    modifier = Modifier.size(42.dp),
                )
            }

            Column(
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Text(
                    text = heading,
                    style = MaterialTheme.typography.headlineLarge,
                    color = colors.onSurface,
                    textAlign = TextAlign.Center,
                )
                Text(
                    text = subtitle,
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.onSurfaceVariant,
                    textAlign = TextAlign.Center,
                )
            }

            // 4-digit PIN dots indicator
            Row(
                horizontalArrangement = Arrangement.spacedBy(14.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                repeat(4) { idx ->
                    val filled = idx < enteredLen
                    val isError = state.vaultError != null
                    Surface(
                        modifier = Modifier.size(54.dp),
                        shape = RoundedCornerShape(16.dp),
                        color = if (filled) colors.primaryContainer else colors.surfaceContainer,
                        border = BorderStroke(
                            width = if (isError || filled) 1.5.dp else 1.dp,
                            color = when {
                                isError -> colors.error
                                filled -> colors.primary
                                else -> colors.outlineVariant
                            },
                        ),
                    ) {
                        Box(contentAlignment = Alignment.Center) {
                            if (filled) {
                                Box(
                                    modifier = Modifier
                                        .size(14.dp)
                                        .clip(CircleShape)
                                        .background(colors.primary),
                                )
                            }
                        }
                    }
                }
            }

            if (state.vaultError != null) {
                Text(
                    text = state.vaultError,
                    style = MaterialTheme.typography.bodyMedium,
                    fontWeight = FontWeight.Medium,
                    color = colors.error,
                    textAlign = TextAlign.Center,
                )
            }

            // Expressive 3×4 tactile numeric keypad (88×66dp pill keys morphing on press)
            Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                val rows = listOf(
                    listOf('1', '2', '3'),
                    listOf('4', '5', '6'),
                    listOf('7', '8', '9'),
                )
                rows.forEach { rowDigits ->
                    Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                        rowDigits.forEach { d ->
                            ExpressiveKeypadButton(
                                label = d.toString(),
                                enabled = !state.vaultBusy,
                                onClick = { onPushDigit(d) },
                            )
                        }
                    }
                }
                Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                    if (showBiometric) {
                        ExpressiveKeypadIconButton(
                            icon = Icons.Outlined.Fingerprint,
                            contentDescription = if (biometricReady) "Unlock with fingerprint" else "Fingerprint setup",
                            highlighted = biometricReady,
                            enabled = !state.vaultBusy,
                            onClick = onBiometricUnlock,
                        )
                    }
                    ExpressiveKeypadButton(
                        label = "0",
                        width = if (showBiometric) 88.dp else 188.dp,
                        enabled = !state.vaultBusy,
                        onClick = { onPushDigit('0') },
                    )
                    ExpressiveKeypadIconButton(
                        icon = Icons.AutoMirrored.Outlined.Backspace,
                        contentDescription = "Backspace",
                        enabled = !state.vaultBusy,
                        onClick = onBackspace,
                    )
                }
            }

            Spacer(modifier = Modifier.height(4.dp))

            // 288dp × 56dp primary pill CTA
            Button(
                onClick = onSubmit,
                enabled = canSubmit,
                modifier = Modifier
                    .width(288.dp)
                    .height(56.dp),
                shape = CircleShape,
                colors = ButtonDefaults.buttonColors(
                    containerColor = colors.primary,
                    contentColor = colors.onPrimary,
                ),
            ) {
                if (state.vaultBusy) {
                    CircularProgressIndicator(
                        modifier = Modifier.size(22.dp),
                        strokeWidth = 2.5.dp,
                        color = colors.onPrimary,
                    )
                } else {
                    Icon(
                        imageVector = ctaIcon,
                        contentDescription = null,
                        modifier = Modifier.size(20.dp),
                    )
                    Spacer(modifier = Modifier.width(8.dp))
                    Text(
                        text = ctaLabel,
                        style = MaterialTheme.typography.titleSmall.copy(fontSize = 16.sp),
                        fontWeight = FontWeight.Bold,
                    )
                }
            }

            Spacer(modifier = Modifier.height(16.dp))
        }
    }
}

@Composable
private fun ExpressiveKeypadButton(
    label: String,
    enabled: Boolean,
    onClick: () -> Unit,
    width: Dp = 88.dp,
) {
    val colors = MaterialTheme.colorScheme
    val haptics = rememberOrbitHaptics()
    val interaction = remember { MutableInteractionSource() }
    val pressed by interaction.collectIsPressedAsState()
    val corner by animateDpAsState(
        targetValue = if (pressed) 14.dp else 34.dp,
        animationSpec = MaterialTheme.motionScheme.fastSpatialSpec(),
        label = "keyCorner",
    )

    Surface(
        onClick = { haptics.tick(); onClick() },
        enabled = enabled,
        interactionSource = interaction,
        modifier = Modifier.size(width, 66.dp),
        shape = RoundedCornerShape(corner),
        color = if (pressed) colors.primary else colors.surfaceContainer,
        contentColor = if (pressed) colors.onPrimary else colors.onSurface,
    ) {
        Box(contentAlignment = Alignment.Center) {
            Text(
                text = label,
                fontFamily = SpaceGroteskFamily,
                fontWeight = FontWeight.SemiBold,
                fontSize = 26.sp,
            )
        }
    }
}

@Composable
private fun ExpressiveKeypadIconButton(
    icon: ImageVector,
    contentDescription: String,
    enabled: Boolean,
    onClick: () -> Unit,
    highlighted: Boolean = false,
) {
    val colors = MaterialTheme.colorScheme
    val haptics = rememberOrbitHaptics()
    val interaction = remember { MutableInteractionSource() }
    val pressed by interaction.collectIsPressedAsState()
    val corner by animateDpAsState(
        targetValue = if (pressed) 14.dp else 34.dp,
        animationSpec = MaterialTheme.motionScheme.fastSpatialSpec(),
        label = "keyIconCorner",
    )

    Surface(
        onClick = { haptics.tick(); onClick() },
        enabled = enabled,
        interactionSource = interaction,
        modifier = Modifier.size(width = 88.dp, height = 66.dp),
        shape = RoundedCornerShape(corner),
        color = when {
            pressed -> colors.primary
            highlighted -> colors.primaryContainer
            else -> colors.surfaceContainer
        },
        contentColor = if (pressed) colors.onPrimary else colors.primary,
    ) {
        Box(contentAlignment = Alignment.Center) {
            Icon(
                imageVector = icon,
                contentDescription = contentDescription,
                modifier = Modifier.size(26.dp),
            )
        }
    }
}
