package app.aeronote.ui.screens

import android.net.Uri
import android.provider.OpenableColumns
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.gestures.BringIntoViewSpec
import androidx.compose.foundation.gestures.LocalBringIntoViewSpec
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.Crossfade
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.animateDpAsState
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.animation.expandVertically
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.scaleIn
import androidx.compose.animation.scaleOut
import androidx.compose.animation.shrinkVertically
import androidx.compose.animation.slideInHorizontally
import androidx.compose.animation.slideOutHorizontally
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.navigationBarsIgnoringVisibility
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsIgnoringVisibility
import androidx.compose.foundation.layout.union
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.MoreVert
import androidx.compose.material.icons.rounded.Share
import app.aeronote.ui.icons.Archive
import app.aeronote.ui.icons.CheckBox
import app.aeronote.ui.icons.Code
import app.aeronote.ui.icons.ContentCopy
import app.aeronote.ui.icons.DeleteOutline
import app.aeronote.ui.icons.Description
import app.aeronote.ui.icons.FileDownload
import app.aeronote.ui.icons.FormatBold
import app.aeronote.ui.icons.FormatItalic
import app.aeronote.ui.icons.FormatListBulleted
import app.aeronote.ui.icons.FormatListNumbered
import app.aeronote.ui.icons.FormatQuote
import app.aeronote.ui.icons.Image as ImageIcon
import app.aeronote.ui.icons.PushPin
import app.aeronote.ui.icons.StrikethroughS
import app.aeronote.ui.icons.Unarchive
import app.aeronote.ui.icons.WarningAmber
import androidx.compose.material3.Button
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.LocalContext
import kotlinx.coroutines.launch
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import app.aeronote.ffi.FfiInlineConflictSegment
import app.aeronote.ffi.FfiNote
import app.aeronote.ui.components.MarkdownFormatAction
import app.aeronote.ui.components.MarkdownPreview
import app.aeronote.ui.components.TEXT_STYLE_FORMAT_ACTIONS
import app.aeronote.ui.components.applyMarkdownFormat
import app.aeronote.ui.components.detectActiveFormats
import app.aeronote.ui.components.handleListContinuationOnEnter
import app.aeronote.ui.components.rememberOrbitHaptics
import app.aeronote.ui.state.EditorMode
import app.aeronote.ui.state.InlineConflictUiState
import app.aeronote.ui.state.AeroNoteUiState
import app.aeronote.ui.theme.DmMonoFamily
import app.aeronote.ui.theme.LocalOrbitColors
import app.aeronote.ui.theme.SpaceGroteskFamily

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun NoteEditorScreen(
    state: AeroNoteUiState,
    onBack: () -> Unit,
    onSetMode: (EditorMode) -> Unit,
    onEdit: (title: String, body: String) -> Unit,
    onToggleChecklist: (Int) -> Unit,
    onTogglePin: () -> Unit,
    onToggleDone: () -> Unit,
    onAddTagClick: () -> Unit,
    onRemoveTag: (String) -> Unit,
    onCopyNote: () -> Unit,
    onCopyCode: (String) -> Unit,
    onShareNote: (Boolean) -> Unit,
    onSaveNote: () -> Unit,
    onDeleteNote: () -> Unit,
    onEnterResolveConflict: () -> Unit = {},
    onToggleConflictVariant: (groupIndex: Int, variantIndex: Int) -> Unit = { _, _ -> },
    onCancelResolveConflict: () -> Unit = {},
    onSaveResolveConflict: () -> Unit = {},
    onImportImage: suspend (Uri) -> Pair<String, String>? = { null },
    onLoadAttachmentBytes: suspend (String) -> ByteArray? = { null },
) {
    val note: FfiNote = state.activeNote ?: return
    val hasConflict = note.hasConflict || state.conflicts.any { it.originalNoteId == note.id }
    val colors = MaterialTheme.colorScheme
    val orbit = LocalOrbitColors.current
    val haptics = rememberOrbitHaptics()
    val scope = rememberCoroutineScope()
    var showOverflow by remember { mutableStateOf(false) }

    val topStripBg by animateColorAsState(
        targetValue = if (note.isPrivate) orbit.vaultStrip else colors.surface,
        animationSpec = tween(220),
        label = "editorTopStripBg",
    )

    // Local TextFieldValue buffers synced strictly on editorRevision bumps so in-place draft
    // materialization (draft ID -> real UUID) never disrupts cursor position or IME composition.
    var titleText by remember(state.editorRevision) { mutableStateOf(note.title) }
    var bodyField by remember(state.editorRevision) {
        mutableStateOf(
            TextFieldValue(
                text = note.body,
                selection = TextRange.Zero,
            )
        )
    }

    val caret = remember { BringIntoViewRequester() }
    val scroll = rememberScrollState()
    var focused by remember { mutableStateOf(false) }
    var layout by remember { mutableStateOf<TextLayoutResult?>(null) }
    LaunchedEffect(scroll.viewportSize, focused, bodyField.selection, layout) {
        val result = layout ?: return@LaunchedEffect
        if (focused && scroll.viewportSize > 0 && result.layoutInput.text.text == bodyField.text) {
            val rect = result.getCursorRect(bodyField.selection.end)
            caret.bringIntoView(rect.inflate(rect.height * 0.45f))
        }
    }

    val activeFormats = remember(bodyField) {
        detectActiveFormats(bodyField.text, bodyField.selection)
    }

    val photoPicker = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.PickVisualMedia(),
    ) { uri ->
        if (uri != null) {
            scope.launch {
                val attached = onImportImage(uri) ?: return@launch
                val (alt, relPath) = attached
                val text = bodyField.text
                val start = bodyField.selection.min.coerceIn(0, text.length)
                val end = bodyField.selection.max.coerceIn(0, text.length)
                val prefix = if (start > 0 && text[start - 1] != '\n') "\n" else ""
                val safeAlt = alt.replace("[", " ").replace("]", " ").replace("\n", " ").trim()
                val snippet = "$prefix![$safeAlt]($relPath)\n"
                val nextText = text.substring(0, start) + snippet + text.substring(end)
                val caretPos = start + snippet.length
                bodyField = TextFieldValue(text = nextText, selection = TextRange(caretPos))
                onEdit(titleText, nextText)
            }
        }
    }

    Column(
        modifier = Modifier
            .fillMaxSize()
            .background(colors.surface)
            .windowInsetsPadding(WindowInsets.navigationBarsIgnoringVisibility.union(WindowInsets.ime)),
    ) {
            // 1. Full-bleed Top Strip (stays tinted for locked notes; Edit | Preview dead-centered)
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .background(topStripBg)
                    .windowInsetsPadding(WindowInsets.statusBarsIgnoringVisibility),
            ) {
                val topBtnBg = if (note.isPrivate) colors.surface.copy(alpha = 0.72f) else colors.surfaceContainer
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .height(60.dp)
                        .padding(horizontal = 12.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    CircleActionButton(
                        icon = Icons.AutoMirrored.Rounded.ArrowBack,
                        contentDescription = "Back",
                        containerColor = topBtnBg,
                        contentColor = colors.onSurface,
                        onClick = onBack,
                    )

                    Spacer(modifier = Modifier.weight(1f))

                    EditorModeToggle(
                        mode = state.editorMode,
                        tintedSurface = note.isPrivate,
                        onSelect = onSetMode,
                    )

                    Spacer(modifier = Modifier.weight(1f))

                    Box {
                        CircleActionButton(
                            icon = Icons.Rounded.MoreVert,
                            contentDescription = "Note actions",
                            containerColor = topBtnBg,
                            contentColor = colors.onSurface,
                            onClick = { haptics.tick(); showOverflow = true },
                        )
                        if (hasConflict) {
                            Box(
                                modifier = Modifier
                                    .align(Alignment.TopEnd)
                                    .padding(top = 6.dp, end = 6.dp)
                                    .size(9.dp)
                                    .clip(CircleShape)
                                    .background(orbit.warn),
                            )
                        }
                        DropdownMenu(
                            expanded = showOverflow,
                            onDismissRequest = { showOverflow = false },
                            shape = RoundedCornerShape(20.dp),
                        ) {
                            if (hasConflict) {
                                DropdownMenuItem(
                                    text = { Text("Resolve conflict", color = orbit.warn, fontWeight = FontWeight.SemiBold) },
                                    leadingIcon = {
                                        Icon(Icons.Outlined.WarningAmber, contentDescription = null, tint = orbit.warn)
                                    },
                                    onClick = {
                                        showOverflow = false
                                        onEnterResolveConflict()
                                    },
                                )
                                HorizontalDivider()
                            }
                            DropdownMenuItem(
                                text = { Text(if (note.pinned) "Unpin note" else "Pin note") },
                                leadingIcon = { Icon(Icons.Outlined.PushPin, contentDescription = null) },
                                onClick = {
                                    onTogglePin()
                                },
                            )
                            DropdownMenuItem(
                                text = { Text(if (note.done) "Unarchive" else "Archive") },
                                leadingIcon = {
                                    Icon(
                                        if (note.done) Icons.Rounded.Unarchive else Icons.Rounded.Archive,
                                        contentDescription = null,
                                    )
                                },
                                onClick = {
                                    showOverflow = false
                                    onToggleDone()
                                },
                            )
                            DropdownMenuItem(
                                text = { Text("Copy note") },
                                leadingIcon = { Icon(Icons.Rounded.ContentCopy, contentDescription = null) },
                                onClick = {
                                    showOverflow = false
                                    onCopyNote()
                                },
                            )
                            if (!note.isPrivate) {
                                DropdownMenuItem(
                                    text = { Text("Share text") },
                                    leadingIcon = { Icon(Icons.Rounded.Share, contentDescription = null) },
                                    onClick = {
                                        showOverflow = false
                                        onShareNote(false)
                                    },
                                )
                                DropdownMenuItem(
                                    text = { Text("Share Markdown file") },
                                    leadingIcon = { Icon(Icons.Rounded.Description, null) },
                                    onClick = {
                                        showOverflow = false
                                        onShareNote(true)
                                    },
                                )
                                DropdownMenuItem(
                                    text = { Text("Save as…") },
                                    leadingIcon = { Icon(Icons.Rounded.FileDownload, null) },
                                    onClick = {
                                        showOverflow = false
                                        onSaveNote()
                                    },
                                )
                            }
                            HorizontalDivider()
                            DropdownMenuItem(
                                text = { Text("Delete note", color = colors.error) },
                                leadingIcon = {
                                    Icon(Icons.Rounded.DeleteOutline, contentDescription = null, tint = colors.error)
                                },
                                onClick = {
                                    showOverflow = false
                                    onDeleteNote()
                                },
                            )
                        }
                    }
                }
            }
            if (note.isPrivate) {
                HorizontalDivider(color = colors.outlineVariant.copy(alpha = 0.65f))
            }

            // The body fills the complete document. Let Compose reveal the caret, never
            // align the whole field to the top when focus or keyboard insets change.
            val defaultScroll = LocalBringIntoViewSpec.current
            val caretScroll = remember(defaultScroll) {
                object : BringIntoViewSpec {
                    override fun calculateScrollDistance(offset: Float, size: Float, containerSize: Float): Float {
                        if (size >= containerSize) return 0f
                        return defaultScroll.calculateScrollDistance(offset, size, containerSize)
                    }
                }
            }
            CompositionLocalProvider(LocalBringIntoViewSpec provides caretScroll) {
                Column(
                    modifier = Modifier
                        .weight(1f)
                        .fillMaxWidth()
                        .verticalScroll(scroll)
                        .padding(horizontal = 22.dp)
                        .padding(top = 14.dp, bottom = 32.dp),
                    verticalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    // Title (Space Grotesk 28sp bold)
                    if (state.editorMode != EditorMode.Edit) {
                        SelectionContainer {
                            Text(
                                text = titleText.trim().ifEmpty { "Untitled" },
                                style = MaterialTheme.typography.headlineLarge,
                                color = colors.onSurface,
                            )
                        }
                    } else {
                        Box(modifier = Modifier.fillMaxWidth()) {
                            if (titleText.isEmpty()) {
                                Text(
                                    text = "Untitled",
                                    style = MaterialTheme.typography.headlineLarge,
                                    color = colors.onSurfaceVariant.copy(alpha = 0.6f),
                                )
                            }
                            BasicTextField(
                                    keyboardOptions = KeyboardOptions(capitalization = KeyboardCapitalization.Sentences),
                                value = titleText,
                                onValueChange = { next ->
                                    titleText = next
                                    onEdit(next, bodyField.text)
                                },
                                textStyle = MaterialTheme.typography.headlineLarge.copy(color = colors.onSurface),
                                cursorBrush = SolidColor(colors.primary),
                                modifier = Modifier.fillMaxWidth(),
                            )
                        }
                    }

                    // Clean reading stat caption
                    Text(
                        text = "${note.wordCount} ${if (note.wordCount == 1u) "word" else "words"}",
                        style = MaterialTheme.typography.labelMedium,
                        color = colors.onSurfaceVariant,
                    )

                    // Expressive Orbit Tag pills + Add Tag pill (exact 32dp height & centered alignment)
                    FlowRow(
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        verticalArrangement = Arrangement.spacedBy(8.dp),
                        itemVerticalAlignment = Alignment.CenterVertically,
                    ) {
                        note.tags.forEach { tag ->
                            EditorTagChip(
                                tag = tag,
                                dotColor = orbit.tagDotColor(tag),
                                onRemove = { onRemoveTag(tag) },
                            )
                        }

                        // Non-`onClick` Surface + inner `.clickable` avoids M3 48dp invisible padding offset!
                        Surface(
                            shape = CircleShape,
                            color = colors.surfaceContainer,
                            contentColor = colors.primary,
                            border = BorderStroke(1.dp, colors.outlineVariant),
                        ) {
                            Row(
                                modifier = Modifier
                                    .height(32.dp)
                                    .clip(CircleShape)
                                    .clickable(onClick = onAddTagClick)
                                    .padding(horizontal = 12.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(4.dp),
                            ) {
                                Icon(Icons.Rounded.Add, contentDescription = null, modifier = Modifier.size(15.dp))
                                Text(
                                    text = "Add tag",
                                    style = MaterialTheme.typography.labelMedium,
                                    fontWeight = FontWeight.SemiBold,
                                )
                            }
                        }
                    }

                    Spacer(modifier = Modifier.height(2.dp))

                    Crossfade(state.editorMode, animationSpec = tween(165), label = "editorBody") { mode ->
                        if (mode == EditorMode.ResolveConflict && state.inlineConflict != null) {
                            InlineConflictPreview(
                                inline = state.inlineConflict,
                                onToggleVariant = { gIdx, vIdx ->
                                    haptics.tick()
                                    onToggleConflictVariant(gIdx, vIdx)
                                },
                                onCopyCode = onCopyCode,
                                loadAttachmentBytes = onLoadAttachmentBytes,
                                vaultUnlocked = state.vaultStatus.unlocked,
                            )
                        } else if (mode != EditorMode.Edit) {
                            MarkdownPreview(
                                body = bodyField.text,
                                onToggleChecklist = onToggleChecklist,
                                onCopyCode = onCopyCode,
                                loadAttachmentBytes = onLoadAttachmentBytes,
                                vaultUnlocked = state.vaultStatus.unlocked,
                            )
                        } else {
                                Box(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .defaultMinSize(minHeight = 200.dp),
                                ) {
                                    if (bodyField.text.isEmpty()) {
                                        Text(
                                            text = if (note.isPrivate) "Write something private…" else "What’s on your mind?",
                                            fontFamily = app.aeronote.ui.theme.InterFamily,
                                            fontSize = 16.sp,
                                            lineHeight = 25.sp,
                                            color = colors.onSurfaceVariant.copy(alpha = 0.65f),
                                        )
                                    }
                                    BasicTextField(
                                        keyboardOptions = KeyboardOptions(capitalization = KeyboardCapitalization.Sentences),
                                        onTextLayout = { layout = it },
                                        value = bodyField,
                                        onValueChange = { next ->
                                            val resolved = handleListContinuationOnEnter(bodyField, next)
                                            bodyField = resolved
                                            onEdit(titleText, resolved.text)
                                        },
                                        textStyle = MaterialTheme.typography.bodyLarge.copy(
                                            fontFamily = app.aeronote.ui.theme.InterFamily,
                                            fontSize = 16.sp,
                                            lineHeight = 25.sp,
                                            color = colors.onSurface,
                                        ),
                                        cursorBrush = SolidColor(colors.primary),
                                        modifier = Modifier
                                            .bringIntoViewRequester(caret)
                                            .onFocusChanged { focused = it.isFocused }
                                            .fillMaxWidth()
                                            .defaultMinSize(minHeight = 200.dp),
                                    )
                                }
                            }
                        }
                    }

            }
        // 3. Bottom-Docked Expressive Formatting Bar OR Resolve Conflict Save / Cancel bar
        AnimatedVisibility(
            visible = state.editorMode == EditorMode.Edit || state.editorMode == EditorMode.ResolveConflict,
            enter = expandVertically(tween(190), expandFrom = Alignment.Top) + fadeIn(tween(150)),
            exit = shrinkVertically(tween(160), shrinkTowards = Alignment.Top) + fadeOut(tween(110)),
        ) {
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 12.dp, vertical = 10.dp),
                contentAlignment = Alignment.Center,
            ) {
                if (state.editorMode == EditorMode.ResolveConflict) {
                    ResolveConflictBottomBar(
                        onCancel = onCancelResolveConflict,
                        onSave = onSaveResolveConflict,
                    )
                } else {
                    ExpressiveEditorFormatBar(
                        activeFormats = activeFormats,
                        onFormat = { action ->
                            val formatted = applyMarkdownFormat(bodyField, action)
                            bodyField = formatted
                            onEdit(titleText, formatted.text)
                        },
                        onAttachImage = {
                            photoPicker.launch(
                                PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly)
                            )
                        },
                    )
                }
            }
        }
    }
}

@Composable
private fun EditorTagChip(
    tag: String,
    dotColor: Color,
    onRemove: () -> Unit,
) {
    val colors = MaterialTheme.colorScheme
    Surface(
        shape = CircleShape,
        color = colors.surfaceContainer,
        contentColor = colors.onSurface,
        border = BorderStroke(1.dp, colors.outlineVariant),
    ) {
        Row(
            modifier = Modifier
                .height(32.dp)
                .padding(start = 10.dp, end = 5.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Box(
                modifier = Modifier
                    .size(7.dp)
                    .clip(CircleShape)
                    .background(dotColor),
            )
            Text(
                text = "#$tag",
                style = MaterialTheme.typography.labelMedium,
                fontWeight = FontWeight.SemiBold,
                color = colors.onSurface,
            )
            Box(
                modifier = Modifier
                    .size(22.dp)
                    .clip(CircleShape)
                    .clickable(onClick = onRemove),
                contentAlignment = Alignment.Center,
            ) {
                Icon(
                    imageVector = Icons.Rounded.Close,
                    contentDescription = "Remove #$tag",
                    tint = colors.onSurfaceVariant,
                    modifier = Modifier.size(13.dp),
                )
            }
        }
    }
}

@Composable
private fun EditorModeToggle(
    mode: EditorMode,
    tintedSurface: Boolean,
    onSelect: (EditorMode) -> Unit,
) {
    val colors = MaterialTheme.colorScheme
    val orbit = LocalOrbitColors.current
    if (mode == EditorMode.ResolveConflict) {
        Surface(
            shape = CircleShape,
            color = if (tintedSurface) colors.surface.copy(alpha = 0.78f) else orbit.warnContainer,
        ) {
            Box(
                modifier = Modifier
                    .height(44.dp)
                    .padding(horizontal = 18.dp),
                contentAlignment = Alignment.Center,
            ) {
                Text(
                    text = "Resolving conflict",
                    style = MaterialTheme.typography.labelLarge,
                    fontWeight = FontWeight.SemiBold,
                    color = orbit.warn,
                )
            }
        }
        return
    }
    val idleBg = if (tintedSurface) colors.surface.copy(alpha = 0.72f) else colors.surfaceContainer
    val outer = 20.dp
    Row(
        horizontalArrangement = Arrangement.spacedBy(3.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        listOf(EditorMode.Edit to "Edit", EditorMode.Preview to "Preview").forEachIndexed { idx, (m, label) ->
            val selected = mode == m
            val isFirst = idx == 0
            val innerCorner by animateDpAsState(
                targetValue = if (selected) outer else 6.dp,
                animationSpec = spring(dampingRatio = 0.72f, stiffness = 500f),
                label = "modeCorner$idx",
            )
            val hPad by animateDpAsState(
                targetValue = if (selected) 21.dp else 18.dp,
                animationSpec = spring(dampingRatio = 0.72f, stiffness = 500f),
                label = "modePad$idx",
            )
            val bg by animateColorAsState(
                targetValue = if (selected) colors.primary else idleBg,
                animationSpec = tween(180),
                label = "modeBg$idx",
            )
            val fg by animateColorAsState(
                targetValue = if (selected) colors.onPrimary else colors.onSurfaceVariant,
                animationSpec = tween(180),
                label = "modeFg$idx",
            )
            val shape = if (isFirst) {
                RoundedCornerShape(topStart = outer, bottomStart = outer, topEnd = innerCorner, bottomEnd = innerCorner)
            } else {
                RoundedCornerShape(topStart = innerCorner, bottomStart = innerCorner, topEnd = outer, bottomEnd = outer)
            }
            Box(
                modifier = Modifier
                    .height(40.dp)
                    .clip(shape)
                    .background(bg)
                    .clickable { onSelect(m) }
                    .padding(horizontal = hPad),
                contentAlignment = Alignment.Center,
            ) {
                Text(
                    text = label,
                    style = MaterialTheme.typography.labelLarge,
                    fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Medium,
                    color = fg,
                )
            }
        }
    }
}

private data class DeviceConflictColors(
    val bg: Color,
    val bgSelected: Color,
    val fg: Color,
)

private fun conflictDeviceColors(deviceIndex: UInt, isDark: Boolean): DeviceConflictColors =
    when ((deviceIndex % 4u).toInt()) {
        0 -> if (isDark) {
            DeviceConflictColors(Color(0xFF1F2B47), Color(0xFF283A63), Color(0xFF9BB8FF))
        } else {
            DeviceConflictColors(Color(0xFFEAF0FF), Color(0xFFD7E2FF), Color(0xFF2545B7))
        }
        1 -> if (isDark) {
            DeviceConflictColors(Color(0xFF332618), Color(0xFF47341E), Color(0xFFF3BE80))
        } else {
            DeviceConflictColors(Color(0xFFFFF3E4), Color(0xFFFFE4C2), Color(0xFF884506))
        }
        2 -> if (isDark) {
            DeviceConflictColors(Color(0xFF1D332D), Color(0xFF25463D), Color(0xFF86DCBE))
        } else {
            DeviceConflictColors(Color(0xFFE7F6EF), Color(0xFFD2EEE1), Color(0xFF146951))
        }
        else -> if (isDark) {
            DeviceConflictColors(Color(0xFF3A221C), Color(0xFF522D24), Color(0xFFFF9678))
        } else {
            DeviceConflictColors(Color(0xFFFFEFE9), Color(0xFFFFDDD3), Color(0xFFB0381C))
        }
    }

@Composable
private fun InlineConflictPreview(
    inline: InlineConflictUiState,
    onToggleVariant: (groupIndex: Int, variantIndex: Int) -> Unit,
    onCopyCode: (String) -> Unit,
    loadAttachmentBytes: suspend (String) -> ByteArray?,
    vaultUnlocked: Boolean,
) {
    val colors = MaterialTheme.colorScheme
    val orbit = LocalOrbitColors.current
    Column(
        modifier = Modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        inline.view.segments.forEach { segment ->
            when (segment) {
                is FfiInlineConflictSegment.Unchanged -> {
                    if (segment.markdown.isNotBlank()) {
                        MarkdownPreview(
                            body = segment.markdown,
                            onToggleChecklist = {},
                            onCopyCode = onCopyCode,
                            loadAttachmentBytes = loadAttachmentBytes,
                            vaultUnlocked = vaultUnlocked,
                            readOnly = true,
                        )
                    }
                }
                is FfiInlineConflictSegment.Conflict -> {
                    val gIdx = segment.groupIndex.toInt()
                    Column(
                        modifier = Modifier.fillMaxWidth(),
                        verticalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        segment.variants.forEachIndexed { vIdx, variant ->
                            val selected = inline.selections
                                .getOrNull(gIdx)
                                ?.getOrNull(vIdx)
                                ?: variant.defaultSelected
                            val palette = conflictDeviceColors(variant.deviceIndex, orbit.isDark)
                            val cardRadius by animateDpAsState(
                                targetValue = if (selected) 20.dp else 12.dp,
                                animationSpec = spring(dampingRatio = 0.72f, stiffness = 500f),
                                label = "conflictRadius_${gIdx}_$vIdx",
                            )
                            val cardBg by animateColorAsState(
                                targetValue = if (selected) palette.bgSelected else palette.bg,
                                animationSpec = tween(180),
                                label = "conflictBg_${gIdx}_$vIdx",
                            )
                            val cardAlpha by animateFloatAsState(
                                targetValue = if (selected) 1f else 0.66f,
                                animationSpec = tween(180),
                                label = "conflictAlpha_${gIdx}_$vIdx",
                            )
                            val chkBg by animateColorAsState(
                                targetValue = if (selected) palette.fg else Color.Transparent,
                                animationSpec = tween(160),
                                label = "conflictChkBg_${gIdx}_$vIdx",
                            )
                            val chkRadius by animateDpAsState(
                                targetValue = if (selected) 7.dp else 5.dp,
                                animationSpec = spring(dampingRatio = 0.7f, stiffness = 550f),
                                label = "conflictChkR_${gIdx}_$vIdx",
                            )
                            Surface(
                                shape = RoundedCornerShape(cardRadius),
                                color = cardBg,
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .alpha(cardAlpha)
                                    .clip(RoundedCornerShape(cardRadius))
                                    .clickable { onToggleVariant(gIdx, vIdx) },
                            ) {
                                Column(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .padding(horizontal = 14.dp, vertical = 12.dp),
                                    verticalArrangement = Arrangement.spacedBy(6.dp),
                                ) {
                                    Row(
                                        modifier = Modifier.fillMaxWidth(),
                                        verticalAlignment = Alignment.CenterVertically,
                                        horizontalArrangement = Arrangement.SpaceBetween,
                                    ) {
                                        Text(
                                            text = variant.deviceLabel,
                                            style = MaterialTheme.typography.labelMedium,
                                            fontWeight = FontWeight.SemiBold,
                                            color = palette.fg,
                                        )
                                        Box(
                                            modifier = Modifier
                                                .size(20.dp)
                                                .clip(RoundedCornerShape(chkRadius))
                                                .background(chkBg)
                                                .border(
                                                    width = 1.75.dp,
                                                    color = palette.fg,
                                                    shape = RoundedCornerShape(chkRadius),
                                                ),
                                            contentAlignment = Alignment.Center,
                                        ) {
                                            if (selected) {
                                                Icon(
                                                    imageVector = Icons.Rounded.Check,
                                                    contentDescription = "Keep version",
                                                    tint = colors.surface,
                                                    modifier = Modifier.size(13.dp),
                                                )
                                            }
                                        }
                                    }
                                    MarkdownPreview(
                                        body = variant.lines.joinToString("\n"),
                                        onToggleChecklist = {},
                                        onCopyCode = onCopyCode,
                                        loadAttachmentBytes = loadAttachmentBytes,
                                        vaultUnlocked = vaultUnlocked,
                                        readOnly = true,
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

@Composable
private fun ResolveConflictBottomBar(
    onCancel: () -> Unit,
    onSave: () -> Unit,
) {
    Row(
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        FilledTonalButton(
            onClick = onCancel,
            shape = CircleShape,
            contentPadding = PaddingValues(horizontal = 22.dp, vertical = 10.dp),
        ) {
            Text("Cancel", fontWeight = FontWeight.SemiBold)
        }
        Button(
            onClick = onSave,
            shape = CircleShape,
            contentPadding = PaddingValues(horizontal = 24.dp, vertical = 10.dp),
        ) {
            Text("Save", fontWeight = FontWeight.Bold)
        }
    }
}

@Composable
private fun ExpressiveEditorFormatBar(
    activeFormats: Set<MarkdownFormatAction>,
    onFormat: (MarkdownFormatAction) -> Unit,
    onAttachImage: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = MaterialTheme.colorScheme
    val haptics = rememberOrbitHaptics()
    var textMenuOpen by remember { mutableStateOf(false) }
    val anyTextStyleActive = activeFormats.any { it in TEXT_STYLE_FORMAT_ACTIONS }
    val toggleHighlighted = textMenuOpen || anyTextStyleActive
    val toggleBg = if (toggleHighlighted) colors.primaryContainer else Color.Transparent
    val toggleFg = if (toggleHighlighted) colors.primary else colors.onSurface

    Surface(
        modifier = modifier,
        shape = CircleShape,
        color = colors.surfaceContainerHighest,
        shadowElevation = 6.dp,
        border = BorderStroke(1.dp, colors.outlineVariant.copy(alpha = 0.7f)),
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 8.dp, vertical = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            // `T` <-> `×` toggle button with crisp scale+fade morph (no awkward spin)
            Box(
                modifier = Modifier
                    .size(40.dp)
                    .clip(CircleShape)
                    .background(toggleBg)
                    .clickable { haptics.tick(); textMenuOpen = !textMenuOpen },
                contentAlignment = Alignment.Center,
            ) {
                AnimatedContent(
                    targetState = textMenuOpen,
                    transitionSpec = {
                        (fadeIn(tween(150)) + scaleIn(tween(180), initialScale = 0.72f)) togetherWith
                            (fadeOut(tween(100)) + scaleOut(tween(140), targetScale = 0.72f))
                    },
                    label = "tToClose",
                ) { isOpen ->
                    if (isOpen) {
                        Icon(
                            imageVector = Icons.Rounded.Close,
                            contentDescription = "Close text styles",
                            tint = toggleFg,
                            modifier = Modifier.size(20.dp),
                        )
                    } else {
                        Text(
                            text = "T",
                            fontFamily = SpaceGroteskFamily,
                            fontWeight = FontWeight.Bold,
                            fontSize = 17.sp,
                            color = toggleFg,
                        )
                    }
                }
            }

            Box(
                modifier = Modifier
                    .padding(horizontal = 2.dp)
                    .width(1.dp)
                    .height(20.dp)
                    .background(colors.outlineVariant),
            )

            AnimatedContent(
                targetState = textMenuOpen,
                transitionSpec = {
                    val dir = if (targetState) 1 else -1
                    (fadeIn(tween(170)) + slideInHorizontally(tween(200)) { dir * it / 6 }) togetherWith
                        (fadeOut(tween(110)) + slideOutHorizontally(tween(150)) { -dir * it / 8 })
                },
                label = "formatBarMode",
            ) { showTextStyles ->
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    if (showTextStyles) {
                        FormatBarTextButton(
                            label = "H1",
                            active = MarkdownFormatAction.H1 in activeFormats,
                            onClick = { onFormat(MarkdownFormatAction.H1) },
                        )
                        FormatBarTextButton(
                            label = "H2",
                            active = MarkdownFormatAction.H2 in activeFormats,
                            onClick = { onFormat(MarkdownFormatAction.H2) },
                        )
                        FormatBarIconButton(
                            icon = Icons.Rounded.FormatBold,
                            contentDescription = "Bold",
                            active = MarkdownFormatAction.Bold in activeFormats,
                            onClick = { onFormat(MarkdownFormatAction.Bold) },
                        )
                        FormatBarIconButton(
                            icon = Icons.Rounded.FormatItalic,
                            contentDescription = "Italic",
                            active = MarkdownFormatAction.Italic in activeFormats,
                            onClick = { onFormat(MarkdownFormatAction.Italic) },
                        )
                        FormatBarIconButton(
                            icon = Icons.Rounded.StrikethroughS,
                            contentDescription = "Strikethrough",
                            active = MarkdownFormatAction.Strike in activeFormats,
                            onClick = { onFormat(MarkdownFormatAction.Strike) },
                        )
                    } else {
                        FormatBarIconButton(
                            icon = Icons.AutoMirrored.Rounded.FormatListBulleted,
                            contentDescription = "Bullet list",
                            active = MarkdownFormatAction.Bullet in activeFormats,
                            onClick = { onFormat(MarkdownFormatAction.Bullet) },
                        )
                        FormatBarIconButton(
                            icon = Icons.Rounded.FormatListNumbered,
                            contentDescription = "Numbered list",
                            active = MarkdownFormatAction.NumberedList in activeFormats,
                            onClick = { onFormat(MarkdownFormatAction.NumberedList) },
                        )
                        FormatBarIconButton(
                            icon = Icons.Outlined.CheckBox,
                            contentDescription = "Checklist",
                            active = MarkdownFormatAction.Checklist in activeFormats,
                            onClick = { onFormat(MarkdownFormatAction.Checklist) },
                        )
                        FormatBarIconButton(
                            icon = Icons.Outlined.Code,
                            contentDescription = "Code",
                            active = MarkdownFormatAction.CodeBlock in activeFormats,
                            onClick = { onFormat(MarkdownFormatAction.CodeBlock) },
                        )
                        FormatBarIconButton(
                            icon = Icons.Rounded.FormatQuote,
                            contentDescription = "Quote",
                            active = MarkdownFormatAction.Quote in activeFormats,
                            onClick = { onFormat(MarkdownFormatAction.Quote) },
                        )
                        FormatBarIconButton(
                            icon = Icons.Outlined.ImageIcon,
                            contentDescription = "Attach image",
                            active = false,
                            onClick = onAttachImage,
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun FormatBarTextButton(
    label: String,
    active: Boolean,
    onClick: () -> Unit,
) {
    val colors = MaterialTheme.colorScheme
    val bg = if (active) colors.primaryContainer else Color.Transparent
    val fg = if (active) colors.primary else colors.onSurface
    val haptics = rememberOrbitHaptics()
    Box(
        modifier = Modifier
            .size(40.dp)
            .clip(CircleShape)
            .background(bg)
            .clickable { haptics.tick(); onClick() },
        contentAlignment = Alignment.Center,
    ) {
        Text(
            text = label,
            fontFamily = SpaceGroteskFamily,
            fontWeight = FontWeight.Bold,
            fontSize = 13.5.sp,
            color = fg,
        )
    }
}

@Composable
private fun FormatBarIconButton(
    icon: ImageVector,
    contentDescription: String,
    active: Boolean,
    onClick: () -> Unit,
) {
    val colors = MaterialTheme.colorScheme
    val bg = if (active) colors.primaryContainer else Color.Transparent
    val fg = if (active) colors.primary else colors.onSurface
    val haptics = rememberOrbitHaptics()
    Box(
        modifier = Modifier
            .size(40.dp)
            .clip(CircleShape)
            .background(bg)
            .clickable { haptics.tick(); onClick() },
        contentAlignment = Alignment.Center,
    ) {
        Icon(
            imageVector = icon,
            contentDescription = contentDescription,
            tint = fg,
            modifier = Modifier.size(20.dp),
        )
    }
}
