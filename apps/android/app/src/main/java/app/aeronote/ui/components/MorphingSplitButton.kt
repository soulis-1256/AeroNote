package app.aeronote.ui.components

import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.EaseInOutQuad
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.wrapContentHeight
import androidx.compose.foundation.layout.wrapContentWidth
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.ripple
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.layout.boundsInRoot
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlin.math.abs
import kotlin.math.roundToInt

/** Expansion direction for [MorphingSplitButton]. */
enum class MorphDirection {
    /** Expands upward from a bottom-anchored floating button (e.g. New Note FAB). */
    Up,
    /** Expands downward in-place in the single-window Compose overlay layer (e.g. Sync peer button). */
    Down,
}

/** One secondary action row inside a [MorphingSplitButton]'s morphed menu. */
data class MorphSplitMenuItem(
    val icon: ImageVector,
    val label: String,
    val tint: Color? = null,
    val onClick: () -> Unit,
)

/**
 * Single-window overlay host for anchored `MorphingSplitButton(direction = Down)` instances.
 * Rendering directly in the root Compose tree avoids Android `Popup` OS-window resizing jitter
 * so Sync and New Note share the exact same 60/120fps morph animation.
 */
@Stable
class MorphOverlayController {
    internal var activeKey by mutableStateOf<Any?>(null)
    internal var overlayContent by mutableStateOf<(@Composable () -> Unit)?>(null)

    internal fun show(key: Any, content: @Composable () -> Unit) {
        activeKey = key
        overlayContent = content
    }

    internal fun clear(key: Any) {
        if (activeKey == key) {
            activeKey = null
            overlayContent = null
        }
    }
}

val LocalMorphOverlayController = compositionLocalOf<MorphOverlayController?> { null }

/** Mount once inside the root full-screen `Box` in `AeroNoteApp`. */
@Composable
fun MorphOverlayLayer(controller: MorphOverlayController) {
    controller.overlayContent?.invoke()
}

/**
 * Reusable Orbit `MorphingSplitButton` super-component.
 *
 * Smoothly morphs a split capsule (`[ Primary | ▾ ]`) into an expanded rounded menu card
 * with synchronized width interpolation, chevron 180° rotation, and staggered item reveal.
 */
@Composable
fun MorphingSplitButton(
    primaryLabel: String,
    items: List<MorphSplitMenuItem>,
    expanded: Boolean,
    onPrimaryClick: () -> Unit,
    onToggleMenu: () -> Unit,
    onDismiss: () -> Unit,
    modifier: Modifier = Modifier,
    primaryIcon: ImageVector? = null,
    direction: MorphDirection = MorphDirection.Up,
    enabled: Boolean = true,
    height: Dp = if (direction == MorphDirection.Up) 56.dp else 42.dp,
    expandedWidth: Dp = if (direction == MorphDirection.Up) 220.dp else 166.dp,
    restWidth: Dp = if (direction == MorphDirection.Up) 168.dp else 104.dp,
    containerColor: Color = MaterialTheme.colorScheme.primary,
    contentColor: Color = MaterialTheme.colorScheme.onPrimary,
    toggleContentDescription: String = "More options",
) {
    val colors = MaterialTheme.colorScheme
    val density = LocalDensity.current
    val timeline = remember { Animatable(if (expanded) 1f else 0f) }
    LaunchedEffect(expanded) {
        val target = if (expanded) 1f else 0f
        val remaining = abs(target - timeline.value)
        timeline.animateTo(
            targetValue = target,
            animationSpec = tween((280 * remaining).roundToInt(), easing = LinearEasing),
        )
    }

    val time = timeline.value
    val progress = EaseInOutQuad.transform((time / 0.88f).coerceAtMost(1f))

    if (direction == MorphDirection.Up) {
        var measuredRestDp by remember { mutableStateOf<Dp?>(null) }
        val isAnimating = expanded || time > 0f
        if (isAnimating) {
            Box(
                modifier = Modifier
                    .fillMaxSize()
                    .background(colors.scrim.copy(alpha = 0.12f * progress))
                    .clickable(
                        interactionSource = remember { MutableInteractionSource() },
                        indication = null,
                        onClickLabel = "Close menu",
                        onClick = onDismiss,
                    ),
            )
        }
        val baseRest = measuredRestDp ?: restWidth
        val targetW = if (expandedWidth > baseRest) expandedWidth else baseRest
        val animatedWidth: Dp? = if (isAnimating) {
            baseRest + (targetW - baseRest) * progress
        } else {
            null
        }
        MorphingCardBody(
            primaryIcon = primaryIcon,
            primaryLabel = primaryLabel,
            items = if (isAnimating) items else emptyList(),
            direction = MorphDirection.Up,
            expanded = expanded,
            enabled = enabled,
            height = height,
            fixedWidth = animatedWidth,
            minWidth = restWidth,
            time = time,
            progress = progress,
            containerColor = containerColor,
            contentColor = contentColor,
            toggleContentDescription = toggleContentDescription,
            onPrimaryClick = onPrimaryClick,
            onToggleMenu = onToggleMenu,
            shadowElevation = 6.dp + 3.dp * progress,
            modifier = modifier.onGloballyPositioned { coords ->
                if (!isAnimating) {
                    val w = with(density) { coords.size.width.toDp() }
                    if (w > 0.dp) measuredRestDp = w
                }
            },
        )
    } else {
        val overlay = LocalMorphOverlayController.current
        val token = remember { Any() }
        var anchorRect by remember { mutableStateOf<Rect?>(null) }
        val showingOverlay = (expanded || time > 0f) && anchorRect != null && overlay != null

        SideEffect {
            val rect = anchorRect
            if (showingOverlay && rect != null && overlay != null) {
                overlay.show(token) {
                    val measuredRestDp = with(density) { rect.width.toDp() }
                    val targetW = if (expandedWidth > measuredRestDp) expandedWidth else measuredRestDp
                    val curWidthDp = measuredRestDp + (targetW - measuredRestDp) * progress
                    val curWidthPx = with(density) { curWidthDp.toPx() }
                    // Pin right edge & top edge strictly to the resting button so chevron never shifts.
                    val offsetX = (rect.right - curWidthPx).roundToInt().coerceAtLeast(16)
                    val offsetY = rect.top.roundToInt().coerceAtLeast(16)

                    Box(modifier = Modifier.fillMaxSize()) {
                        Box(
                            modifier = Modifier
                                .fillMaxSize()
                                .background(colors.scrim.copy(alpha = 0.12f * progress))
                                .clickable(
                                    interactionSource = remember { MutableInteractionSource() },
                                    indication = null,
                                    onClickLabel = "Close menu",
                                    onClick = onDismiss,
                                ),
                        )
                        Box(
                            modifier = Modifier.offset { IntOffset(offsetX, offsetY) },
                        ) {
                            MorphingCardBody(
                                primaryIcon = primaryIcon,
                                primaryLabel = primaryLabel,
                                items = items,
                                direction = MorphDirection.Down,
                                expanded = expanded,
                                enabled = enabled,
                                height = height,
                                fixedWidth = curWidthDp,
                                minWidth = restWidth,
                                time = time,
                                progress = progress,
                                containerColor = containerColor,
                                contentColor = contentColor,
                                toggleContentDescription = toggleContentDescription,
                                onPrimaryClick = {
                                    onDismiss()
                                    onPrimaryClick()
                                },
                                onToggleMenu = onToggleMenu,
                                shadowElevation = 4.dp + 4.dp * progress,
                            )
                        }
                    }
                }
            } else {
                overlay?.clear(token)
            }
        }

        DisposableEffect(token) {
            onDispose { overlay?.clear(token) }
        }

        // Resting in-flow pill wraps its label naturally (never clips) and preserves parent layout.
        MorphingCardBody(
            primaryIcon = primaryIcon,
            primaryLabel = primaryLabel,
            items = emptyList(),
            direction = MorphDirection.Down,
            expanded = false,
            enabled = enabled && !showingOverlay,
            height = height,
            fixedWidth = null,
            minWidth = restWidth,
            time = 0f,
            progress = 0f,
            containerColor = containerColor,
            contentColor = contentColor,
            toggleContentDescription = toggleContentDescription,
            onPrimaryClick = onPrimaryClick,
            onToggleMenu = onToggleMenu,
            shadowElevation = 0.dp,
            modifier = modifier
                .onGloballyPositioned { coords ->
                    anchorRect = coords.boundsInRoot()
                }
                .graphicsLayer { alpha = if (showingOverlay) 0f else 1f },
        )
    }
}

@Composable
private fun MorphingCardBody(
    primaryIcon: ImageVector?,
    primaryLabel: String,
    items: List<MorphSplitMenuItem>,
    direction: MorphDirection,
    expanded: Boolean,
    enabled: Boolean,
    height: Dp,
    fixedWidth: Dp?,
    minWidth: Dp,
    time: Float,
    progress: Float,
    containerColor: Color,
    contentColor: Color,
    toggleContentDescription: String,
    onPrimaryClick: () -> Unit,
    onToggleMenu: () -> Unit,
    shadowElevation: Dp,
    modifier: Modifier = Modifier,
) {
    val compact = height < 48.dp
    val restRadius = height / 2
    val expandedRadius = if (compact) 18.dp else 20.dp
    val cornerRadius = restRadius - (restRadius - expandedRadius) * progress
    val baseStartPadding = if (compact) 14.dp else 18.dp
    val startPadding = baseStartPadding + (if (compact) 4.dp else 6.dp) * progress
    val rowHeight = if (compact) 44.dp else 48.dp
    val extraPad = 4.dp
    val drawerHeight = if (items.isEmpty()) 0.dp else (rowHeight * items.size + extraPad) * progress

    val widthMod = if (fixedWidth != null) {
        modifier.width(fixedWidth)
    } else {
        modifier.wrapContentWidth()
    }

    Surface(
        modifier = widthMod,
        shape = RoundedCornerShape(cornerRadius),
        color = containerColor,
        contentColor = contentColor,
        shadowElevation = shadowElevation,
    ) {
        Column(modifier = if (fixedWidth != null) Modifier.fillMaxWidth() else Modifier.wrapContentWidth()) {
            if (direction == MorphDirection.Up && items.isNotEmpty()) {
                MenuRowsColumn(
                    items = items,
                    direction = direction,
                    drawerHeight = drawerHeight,
                    rowHeight = rowHeight,
                    startPadding = startPadding,
                    compact = compact,
                    time = time,
                    expanded = expanded,
                    contentColor = contentColor,
                )
            }

            // Primary split pill bar: [ Primary | ▾ ]
            Row(
                modifier = (if (fixedWidth != null) Modifier.fillMaxWidth() else Modifier.wrapContentWidth())
                    .height(height),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Row(
                    modifier = (if (fixedWidth != null) Modifier.weight(1f) else Modifier.wrapContentWidth())
                        .fillMaxHeight()
                        .clip(CircleShape)
                        .clickable(enabled = enabled, onClick = onPrimaryClick)
                        .padding(start = startPadding, end = if (compact) 12.dp else 16.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(if (compact) 6.dp else 7.dp),
                ) {
                    if (primaryIcon != null) {
                        Icon(
                            imageVector = primaryIcon,
                            contentDescription = null,
                            modifier = Modifier.size(if (compact) 18.dp else 21.dp),
                        )
                    }
                    Text(
                        text = primaryLabel,
                        style = MaterialTheme.typography.labelLarge.copy(
                            fontSize = if (compact) 13.5.sp else 15.sp,
                        ),
                        fontWeight = FontWeight.Bold,
                        maxLines = 1,
                        softWrap = false,
                    )
                }
                Box(
                    modifier = Modifier
                        .width(1.dp)
                        .height(if (compact) 20.dp else 24.dp)
                        .background(contentColor.copy(alpha = 0.34f), CircleShape),
                )
                Box(
                    modifier = Modifier
                        .width(if (compact) 38.dp else 46.dp)
                        .fillMaxHeight()
                        .clickable(
                            interactionSource = null,
                            indication = ripple(bounded = false, radius = if (compact) 18.dp else 20.dp),
                            onClick = onToggleMenu,
                        ),
                    contentAlignment = Alignment.Center,
                ) {
                    Icon(
                        imageVector = Icons.Rounded.KeyboardArrowDown,
                        contentDescription = toggleContentDescription,
                        modifier = Modifier
                            .size(if (compact) 19.dp else 22.dp)
                            .rotate(180f * progress),
                    )
                }
            }

            if (direction == MorphDirection.Down && items.isNotEmpty()) {
                MenuRowsColumn(
                    items = items,
                    direction = direction,
                    drawerHeight = drawerHeight,
                    rowHeight = rowHeight,
                    startPadding = startPadding,
                    compact = compact,
                    time = time,
                    expanded = expanded,
                    contentColor = contentColor,
                )
            }
        }
    }
}

@Composable
private fun MenuRowsColumn(
    items: List<MorphSplitMenuItem>,
    direction: MorphDirection,
    drawerHeight: Dp,
    rowHeight: Dp,
    startPadding: Dp,
    compact: Boolean,
    time: Float,
    expanded: Boolean,
    contentColor: Color,
) {
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .height(drawerHeight)
            .clipToBounds()
            .wrapContentHeight(
                align = if (direction == MorphDirection.Up) Alignment.Bottom else Alignment.Top,
                unbounded = true,
            )
            .then(if (expanded) Modifier else Modifier.clearAndSetSemantics { }),
    ) {
        val count = items.size.coerceAtLeast(1)
        items.forEachIndexed { idx, item ->
            val distFromPill = if (direction == MorphDirection.Up) count - 1 - idx else idx
            val startAt = (0.34f + distFromPill * 0.20f).coerceAtMost(0.62f)
            val span = (1f - startAt).coerceAtLeast(0.32f)
            val reveal = ((time - startAt) / span).coerceIn(0f, 1f)
            val slideSign = if (direction == MorphDirection.Up) 1f else -1f
            val rowTint = item.tint ?: contentColor

            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .height(rowHeight)
                    .graphicsLayer {
                        alpha = reveal
                        translationY = 6.dp.toPx() * (1f - reveal) * slideSign
                    }
                    .clip(RoundedCornerShape(14.dp))
                    .clickable(enabled = expanded && reveal > 0f, onClick = item.onClick)
                    .padding(start = startPadding, end = if (compact) 14.dp else 16.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(if (compact) 8.dp else 9.dp),
            ) {
                Icon(
                    imageVector = item.icon,
                    contentDescription = null,
                    tint = rowTint,
                    modifier = Modifier.size(if (compact) 18.dp else 20.dp),
                )
                Text(
                    text = item.label,
                    style = MaterialTheme.typography.labelLarge.copy(
                        fontSize = if (compact) 13.5.sp else 14.sp,
                    ),
                    color = rowTint,
                    fontWeight = FontWeight.SemiBold,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
    }
}
