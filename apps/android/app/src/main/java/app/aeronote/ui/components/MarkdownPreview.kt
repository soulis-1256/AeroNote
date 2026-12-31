package app.aeronote.ui.components

import android.content.Context
import android.content.Intent
import android.graphics.BitmapFactory
import android.widget.Toast
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.animateDpAsState
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.DisableSelection
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.Share
import app.aeronote.ui.icons.Code
import app.aeronote.ui.icons.ContentCopy
import app.aeronote.ui.icons.FileDownload
import app.aeronote.ui.icons.Image as ImageIcon
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.content.FileProvider
import app.aeronote.ui.theme.DmMonoFamily
import app.aeronote.ui.theme.LocalOrbitColors
import app.aeronote.ui.theme.OrbitExtendedColors
import java.io.File
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

private sealed interface MdBlock {
    data object Blank : MdBlock
    data class Heading(val level: Int, val text: String) : MdBlock
    data class Paragraph(val text: String) : MdBlock
    data class Bullet(val text: String) : MdBlock
    data class OrderedItem(val number: Long, val text: String) : MdBlock
    data class Checklist(val index: Int, val checked: Boolean, val text: String) : MdBlock
    data class Image(val alt: String, val path: String) : MdBlock
    data class Blockquote(val text: String) : MdBlock
    data class CodeBlock(val language: String, val code: String) : MdBlock
}

/**
 * Parses Markdown into preview blocks with 1:1 checklist index alignment against
 * `aeronote_domain::parse_checklist_items` (handles indented items, `-`/`*`, and empty tasks).
 */
private fun parseMarkdownBlocks(body: String): List<MdBlock> {
    val blocks = mutableListOf<MdBlock>()
    val lines = body.removeSuffix("\n").lines()
    var i = 0
    var checklistIndex = 0

    while (i < lines.size) {
        val rawLine = lines[i]
        val trimmed = rawLine.trim()
        val trimmedStart = rawLine.trimStart()

        if (trimmedStart.startsWith("```")) {
            val lang = trimmedStart.removePrefix("```").trim()
            val codeLines = mutableListOf<String>()
            i++
            while (i < lines.size && !lines[i].trimStart().startsWith("```")) {
                codeLines.add(lines[i])
                i++
            }
            if (i < lines.size) i++
            blocks.add(MdBlock.CodeBlock(lang, codeLines.joinToString("\n")))
            continue
        }

        if (trimmed.isEmpty()) {
            if (body.isNotEmpty()) blocks.add(MdBlock.Blank)
            i++
            continue
        }

        val imageMatch = parseMarkdownImageLine(trimmed)
        if (imageMatch != null) {
            blocks.add(MdBlock.Image(imageMatch.first, imageMatch.second))
            i++
            continue
        }

        // Exact checklist match aligned with aeronote-domain
        val checkMatch = parseChecklistLine(trimmedStart)
        if (checkMatch != null) {
            blocks.add(MdBlock.Checklist(checklistIndex, checkMatch.first, checkMatch.second))
            checklistIndex++
            i++
            continue
        }

        when {
            trimmed.startsWith("### ") -> {
                blocks.add(MdBlock.Heading(3, trimmed.removePrefix("### ")))
            }
            trimmed.startsWith("## ") -> {
                blocks.add(MdBlock.Heading(2, trimmed.removePrefix("## ")))
            }
            trimmed.startsWith("# ") -> {
                blocks.add(MdBlock.Heading(1, trimmed.removePrefix("# ")))
            }
            trimmedStart.startsWith("> ") || trimmedStart == ">" -> {
                val quoteText = trimmedStart.removePrefix(">").trimStart()
                blocks.add(MdBlock.Blockquote(quoteText))
            }
            trimmedStart.startsWith("- ") || trimmedStart.startsWith("* ") -> {
                blocks.add(MdBlock.Bullet(trimmedStart.drop(2)))
            }
            else -> {
                val ordered = parseOrderedPrefix(trimmedStart)
                if (ordered != null) {
                    blocks.add(MdBlock.OrderedItem(ordered.first, trimmedStart.drop(ordered.second)))
                } else {
                    blocks.add(MdBlock.Paragraph(rawLine))
                }
            }
        }
        i++
    }
    return blocks
}

private fun parseChecklistLine(trimmedStart: String): Pair<Boolean, String>? {
    val rest = when {
        trimmedStart.startsWith("- [") -> trimmedStart.drop(3)
        trimmedStart.startsWith("* [") -> trimmedStart.drop(3)
        else -> return null
    }
    if (rest.length < 2 || rest[1] != ']') return null
    val checked = when (rest[0]) {
        ' ' -> false
        'x', 'X' -> true
        else -> return null
    }
    val afterBracket = rest.drop(2)
    if (afterBracket.isNotEmpty() && !afterBracket[0].isWhitespace()) return null
    return checked to afterBracket.trimStart()
}

private fun parseMarkdownImageLine(trimmed: String): Pair<String, String>? {
    if (!trimmed.startsWith("![") || !trimmed.endsWith(")")) return null
    val closeBracket = trimmed.indexOf("](", startIndex = 2)
    if (closeBracket < 2) return null
    val alt = trimmed.substring(2, closeBracket)
    val inner = trimmed.substring(closeBracket + 2, trimmed.length - 1).trim()
    if (inner.isEmpty()) return null
    val target = if (inner.startsWith("<")) {
        val endAngle = inner.indexOf('>')
        if (endAngle <= 1) return null
        inner.substring(1, endAngle).trim()
    } else {
        inner.split(Regex("\\s+"), limit = 2).firstOrNull().orEmpty()
    }
    if (target.isEmpty()) return null
    return alt to target
}

private class LoadedImageAttachment(
    val bitmap: ImageBitmap,
    val bytes: ByteArray,
    val width: Int,
    val height: Int,
    val formatLabel: String,
    val extension: String,
    val mimeType: String,
)

private fun detectImageFormat(path: String, bytes: ByteArray): Triple<String, String, String> {
    if (bytes.size >= 8 &&
        bytes[0] == 0x89.toByte() &&
        bytes[1] == 0x50.toByte() &&
        bytes[2] == 0x4E.toByte() &&
        bytes[3] == 0x47.toByte()
    ) {
        return Triple("PNG", "png", "image/png")
    }
    if (bytes.size >= 3 &&
        bytes[0] == 0xFF.toByte() &&
        bytes[1] == 0xD8.toByte() &&
        bytes[2] == 0xFF.toByte()
    ) {
        return Triple("JPEG", "jpg", "image/jpeg")
    }
    if (bytes.size >= 12 &&
        bytes[0] == 'R'.code.toByte() &&
        bytes[1] == 'I'.code.toByte() &&
        bytes[8] == 'W'.code.toByte() &&
        bytes[9] == 'E'.code.toByte()
    ) {
        return Triple("WebP", "webp", "image/webp")
    }
    if (bytes.size >= 6 &&
        bytes[0] == 'G'.code.toByte() &&
        bytes[1] == 'I'.code.toByte() &&
        bytes[2] == 'F'.code.toByte()
    ) {
        return Triple("GIF", "gif", "image/gif")
    }
    return when (path.substringAfterLast('.', "").lowercase()) {
        "jpg", "jpeg" -> Triple("JPEG", "jpg", "image/jpeg")
        "webp" -> Triple("WebP", "webp", "image/webp")
        "gif" -> Triple("GIF", "gif", "image/gif")
        else -> Triple("PNG", "png", "image/png")
    }
}

private fun decodeImageAttachment(
    path: String,
    bytes: ByteArray,
    maxDim: Int = 2048,
): LoadedImageAttachment? {
    val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
    BitmapFactory.decodeByteArray(bytes, 0, bytes.size, bounds)
    if (bounds.outWidth <= 0 || bounds.outHeight <= 0) return null
    var sample = 1
    while (bounds.outWidth / sample > maxDim || bounds.outHeight / sample > maxDim) {
        sample *= 2
    }
    val opts = BitmapFactory.Options().apply { inSampleSize = sample }
    val bmp = BitmapFactory.decodeByteArray(bytes, 0, bytes.size, opts)?.asImageBitmap() ?: return null
    val (label, ext, mime) = detectImageFormat(path, bytes)
    return LoadedImageAttachment(
        bitmap = bmp,
        bytes = bytes,
        width = bounds.outWidth,
        height = bounds.outHeight,
        formatLabel = label,
        extension = ext,
        mimeType = mime,
    )
}

private fun meaningfulImageCaption(alt: String): String? {
    val trimmed = alt.trim()
    if (trimmed.isEmpty()) return null
    val lower = trimmed.lowercase()
    if (lower in setOf("image", "img", "photo", "picture", "pasted image", "screenshot")) {
        return null
    }
    val autoPrefixes = listOf(
        "pasted-", "pasted_", "img_", "img-", "pxl_",
        "screenshot_", "screenshot-", "uploaded_media_", "image-", "image_",
    )
    if (autoPrefixes.any { lower.startsWith(it) }) return null
    if (listOf(".png", ".jpg", ".jpeg", ".webp", ".gif").any { lower.endsWith(it) }) return null
    return trimmed
}

private fun formatByteSize(bytes: Int): String = when {
    bytes < 1024 -> "$bytes B"
    bytes < 1024 * 1024 -> "${(bytes + 512) / 1024} KB"
    else -> {
        val tenths = (bytes.toLong() * 10L + 524_288L) / (1024L * 1024L)
        "${tenths / 10}.${tenths % 10} MB"
    }
}

private fun sanitizeImageExportName(alt: String, ext: String): String {
    val stem = buildString {
        for (ch in alt.trim()) {
            when {
                ch.isLetterOrDigit() || ch == '-' || ch == '_' || ch == '.' -> append(ch)
                ch.isWhitespace() && isNotEmpty() && last() != '-' -> append('-')
            }
        }
    }.trim('.', '-')
    val cleanExt = ext.trimStart('.').lowercase().ifEmpty { "png" }
    if (stem.isEmpty()) return "image.$cleanExt"
    return if (stem.lowercase().endsWith(".$cleanExt")) stem else "$stem.$cleanExt"
}

private fun writeSharedAttachmentUri(
    context: Context,
    bytes: ByteArray,
    alt: String,
    extension: String,
): android.net.Uri {
    val exportName = sanitizeImageExportName(alt, extension)
    val folder = File(context.cacheDir, "shared").apply { mkdirs() }
    folder.listFiles()
        ?.filter { it.lastModified() < System.currentTimeMillis() - 86_400_000L }
        ?.forEach { it.delete() }
    val tmp = File.createTempFile("img-", ".$extension", folder)
    tmp.writeBytes(bytes)
    return FileProvider.getUriForFile(context, context.packageName + ".files", tmp, exportName)
}

@Composable
fun MarkdownPreview(
    body: String,
    onToggleChecklist: (Int) -> Unit,
    onCopyCode: (String) -> Unit,
    loadAttachmentBytes: suspend (String) -> ByteArray? = { null },
    vaultUnlocked: Boolean = false,
    readOnly: Boolean = false,
    wrapInSelectionContainer: Boolean = true,
    modifier: Modifier = Modifier,
) {
    val blocks = remember(body) { parseMarkdownBlocks(body) }
    val colors = MaterialTheme.colorScheme
    val orbit = LocalOrbitColors.current
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var pendingSaveBytes by remember { mutableStateOf<ByteArray?>(null) }
    val saveLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.CreateDocument("image/*")
    ) { uri ->
        val bytes = pendingSaveBytes
        pendingSaveBytes = null
        if (uri != null && bytes != null) {
            scope.launch(Dispatchers.IO) {
                val ok = runCatching {
                    checkNotNull(context.contentResolver.openOutputStream(uri)).use { out ->
                        out.write(bytes)
                    }
                }.isSuccess
                withContext(Dispatchers.Main) {
                    Toast.makeText(
                        context,
                        if (ok) "Saved image" else "Couldn't save image",
                        Toast.LENGTH_SHORT,
                    ).show()
                }
            }
        }
    }

    if (blocks.isEmpty()) {
        if (readOnly) return
        Text(
            text = "Empty note",
            style = MaterialTheme.typography.bodyLarge,
            color = colors.onSurfaceVariant,
            modifier = modifier.padding(vertical = 8.dp),
        )
        return
    }

    val previewColumn: @Composable () -> Unit = {
        Column(
            modifier = Modifier.fillMaxWidth(),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            blocks.forEach { block ->
                when (block) {
                    MdBlock.Blank -> Spacer(Modifier.height(9.dp))
                    is MdBlock.Heading -> {
                        val style = when (block.level) {
                            1 -> MaterialTheme.typography.headlineMedium
                            2 -> MaterialTheme.typography.titleLarge
                            else -> MaterialTheme.typography.titleMedium
                        }
                        Text(
                            text = buildInlineMarkdown(block.text, colors.onSurface, colors.primary, colors.primaryContainer),
                            style = style,
                            color = colors.onSurface,
                            modifier = Modifier.padding(top = if (block.level <= 2) 10.dp else 6.dp, bottom = 2.dp),
                        )
                    }

                    is MdBlock.Paragraph -> {
                        Text(
                            text = buildInlineMarkdown(block.text, colors.onSurface, colors.primary, colors.primaryContainer),
                            style = MaterialTheme.typography.bodyLarge.copy(lineHeight = 25.sp),
                            color = colors.onSurface,
                        )
                    }

                    is MdBlock.Bullet -> {
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            verticalAlignment = Alignment.Top,
                        ) {
                            DisableSelection {
                                Text(
                                    text = "•",
                                    color = colors.primary,
                                    style = MaterialTheme.typography.bodyLarge.copy(fontWeight = FontWeight.Bold),
                                    modifier = Modifier.padding(start = 6.dp, end = 12.dp),
                                )
                            }
                            Text(
                                text = buildInlineMarkdown(block.text, colors.onSurface, colors.primary, colors.primaryContainer),
                                style = MaterialTheme.typography.bodyLarge.copy(lineHeight = 25.sp),
                                color = colors.onSurface,
                                modifier = Modifier.weight(1f),
                            )
                        }
                    }

                    is MdBlock.OrderedItem -> {
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            verticalAlignment = Alignment.Top,
                        ) {
                            DisableSelection {
                                Text(
                                    text = "${block.number}.",
                                    color = colors.primary,
                                    fontFamily = DmMonoFamily,
                                    fontWeight = FontWeight.SemiBold,
                                    fontSize = 14.5.sp,
                                    lineHeight = 25.sp,
                                    textAlign = TextAlign.End,
                                    modifier = Modifier
                                        .widthIn(min = 26.dp)
                                        .padding(end = 10.dp),
                                )
                            }
                            Text(
                                text = buildInlineMarkdown(block.text, colors.onSurface, colors.primary, colors.primaryContainer),
                                style = MaterialTheme.typography.bodyLarge.copy(lineHeight = 25.sp),
                                color = colors.onSurface,
                                modifier = Modifier.weight(1f),
                            )
                        }
                    }

                    is MdBlock.Checklist -> {
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .padding(vertical = 2.dp),
                            verticalAlignment = Alignment.Top,
                        ) {
                            val boxBg by animateColorAsState(
                                targetValue = if (block.checked) colors.primary else Color.Transparent,
                                animationSpec = tween(160),
                                label = "chkBg${block.index}",
                            )
                            val boxBorder by animateColorAsState(
                                targetValue = if (block.checked) colors.primary else colors.onSurfaceVariant,
                                animationSpec = tween(160),
                                label = "chkBorder${block.index}",
                            )
                            val boxRadius by animateDpAsState(
                                targetValue = if (block.checked) 9.dp else 6.dp,
                                animationSpec = spring(dampingRatio = 0.7f, stiffness = 550f),
                                label = "chkRadius${block.index}",
                            )
                            // Toggle strictly on the generous 40dp checkbox target so long-pressing
                            // checklist text selects cleanly without accidentally toggling the task.
                            DisableSelection {
                                Box(
                                    modifier = Modifier
                                        .size(38.dp)
                                        .clip(RoundedCornerShape(10.dp))
                                        .then(
                                            if (readOnly) Modifier else Modifier.clickable { onToggleChecklist(block.index) }
                                        ),
                                    contentAlignment = Alignment.CenterStart,
                                ) {
                                    Box(
                                        modifier = Modifier
                                            .padding(start = 2.dp)
                                            .size(22.dp)
                                            .clip(RoundedCornerShape(boxRadius))
                                            .background(boxBg)
                                            .border(
                                                width = 2.dp,
                                                color = boxBorder,
                                                shape = RoundedCornerShape(boxRadius),
                                            ),
                                        contentAlignment = Alignment.Center,
                                    ) {
                                        if (block.checked) {
                                            Icon(
                                                imageVector = Icons.Rounded.Check,
                                                contentDescription = "Checked",
                                                tint = colors.onPrimary,
                                                modifier = Modifier.size(14.dp),
                                            )
                                        }
                                    }
                                }
                            }
                            Spacer(modifier = Modifier.width(4.dp))
                            val labelColor = if (block.checked) colors.onSurfaceVariant else colors.onSurface
                            Text(
                                text = buildInlineMarkdown(
                                    block.text,
                                    labelColor,
                                    colors.primary,
                                    colors.primaryContainer,
                                    strikeAll = block.checked,
                                ),
                                style = MaterialTheme.typography.bodyLarge.copy(lineHeight = 25.sp),
                                color = labelColor,
                                modifier = Modifier
                                    .weight(1f)
                                    .padding(top = 6.dp),
                            )
                        }
                    }

                    is MdBlock.Image -> {
                        val isPrivate = block.path.trim().trimStart('.', '/').startsWith("private/")
                        val attachment by produceState<LoadedImageAttachment?>(
                            initialValue = null,
                            key1 = block.path,
                            key2 = vaultUnlocked,
                        ) {
                            value = withContext(Dispatchers.IO) {
                                loadAttachmentBytes(block.path)?.let { decodeImageAttachment(block.path, it) }
                            }
                        }
                        val loaded = attachment
                        val caption = meaningfulImageCaption(block.alt)
                        DisableSelection {
                            if (loaded != null) {
                                Surface(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .padding(vertical = 4.dp)
                                        .clip(RoundedCornerShape(20.dp))
                                        .then(
                                            if (!isPrivate) {
                                                Modifier.clickable {
                                                    scope.launch {
                                                        runCatching {
                                                            val uri = withContext(Dispatchers.IO) {
                                                                writeSharedAttachmentUri(
                                                                    context,
                                                                    loaded.bytes,
                                                                    block.alt,
                                                                    loaded.extension,
                                                                )
                                                            }
                                                            val intent = Intent(Intent.ACTION_VIEW).apply {
                                                                setDataAndType(uri, loaded.mimeType)
                                                                addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
                                                            }
                                                            context.startActivity(intent)
                                                        }.onFailure {
                                                            Toast.makeText(
                                                                context,
                                                                "No image viewer available",
                                                                Toast.LENGTH_SHORT,
                                                            ).show()
                                                        }
                                                    }
                                                }
                                            } else {
                                                Modifier
                                            }
                                        ),
                                    shape = RoundedCornerShape(20.dp),
                                    color = colors.surfaceContainer,
                                ) {
                                    Column(modifier = Modifier.fillMaxWidth()) {
                                        Image(
                                            bitmap = loaded.bitmap,
                                            contentDescription = caption ?: "Attached image",
                                            contentScale = ContentScale.Fit,
                                            modifier = Modifier
                                                .fillMaxWidth()
                                                .heightIn(max = 380.dp),
                                        )
                                        Row(
                                            modifier = Modifier
                                                .fillMaxWidth()
                                                .padding(start = 14.dp, end = 6.dp, top = 6.dp, bottom = 6.dp),
                                            verticalAlignment = Alignment.CenterVertically,
                                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                                        ) {
                                            Column(modifier = Modifier.weight(1f)) {
                                                if (caption != null) {
                                                    Text(
                                                        text = caption,
                                                        style = MaterialTheme.typography.labelMedium,
                                                        color = colors.onSurface,
                                                        maxLines = 1,
                                                        overflow = TextOverflow.Ellipsis,
                                                    )
                                                }
                                                Text(
                                                    text = "${loaded.formatLabel} · ${loaded.width}×${loaded.height} · ${formatByteSize(loaded.bytes.size)}",
                                                    fontFamily = DmMonoFamily,
                                                    fontSize = 11.sp,
                                                    color = colors.onSurfaceVariant,
                                                    maxLines = 1,
                                                    overflow = TextOverflow.Ellipsis,
                                                )
                                            }
                                            IconButton(
                                                onClick = {
                                                    pendingSaveBytes = loaded.bytes
                                                    saveLauncher.launch(
                                                        sanitizeImageExportName(block.alt, loaded.extension)
                                                    )
                                                },
                                                modifier = Modifier.size(36.dp),
                                            ) {
                                                Icon(
                                                    imageVector = Icons.Rounded.FileDownload,
                                                    contentDescription = "Save image",
                                                    tint = colors.onSurfaceVariant,
                                                    modifier = Modifier.size(19.dp),
                                                )
                                            }
                                            if (!isPrivate) {
                                                IconButton(
                                                    onClick = {
                                                        scope.launch {
                                                            runCatching {
                                                                val uri = withContext(Dispatchers.IO) {
                                                                    writeSharedAttachmentUri(
                                                                        context,
                                                                        loaded.bytes,
                                                                        block.alt,
                                                                        loaded.extension,
                                                                    )
                                                                }
                                                                val intent = Intent(Intent.ACTION_SEND).apply {
                                                                    type = loaded.mimeType
                                                                    putExtra(Intent.EXTRA_STREAM, uri)
                                                                    addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
                                                                }
                                                                context.startActivity(
                                                                    Intent.createChooser(intent, "Share image")
                                                                )
                                                            }.onFailure {
                                                                Toast.makeText(
                                                                    context,
                                                                    "Couldn't share image",
                                                                    Toast.LENGTH_SHORT,
                                                                ).show()
                                                            }
                                                        }
                                                    },
                                                    modifier = Modifier.size(36.dp),
                                                ) {
                                                    Icon(
                                                        imageVector = Icons.Rounded.Share,
                                                        contentDescription = "Share image",
                                                        tint = colors.onSurfaceVariant,
                                                        modifier = Modifier.size(19.dp),
                                                    )
                                                }
                                            }
                                        }
                                    }
                                }
                            } else {
                                val reason = when {
                                    block.path.startsWith("private/") && !vaultUnlocked -> "Unlock private notes to view image"
                                    block.path.contains("://") -> "External image links are not loaded"
                                    else -> "Image unavailable"
                                }
                                Surface(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .padding(vertical = 4.dp),
                                    shape = RoundedCornerShape(14.dp),
                                    color = colors.surfaceContainer,
                                    border = BorderStroke(1.dp, colors.outlineVariant),
                                ) {
                                    Row(
                                        modifier = Modifier
                                            .fillMaxWidth()
                                            .padding(horizontal = 12.dp, vertical = 10.dp),
                                        verticalAlignment = Alignment.CenterVertically,
                                        horizontalArrangement = Arrangement.spacedBy(10.dp),
                                    ) {
                                        Icon(
                                            imageVector = Icons.Outlined.ImageIcon,
                                            contentDescription = null,
                                            tint = colors.onSurfaceVariant,
                                            modifier = Modifier.size(20.dp),
                                        )
                                        Column(modifier = Modifier.weight(1f)) {
                                            Text(
                                                text = block.alt.ifBlank { block.path },
                                                style = MaterialTheme.typography.labelLarge,
                                                color = colors.onSurface,
                                                maxLines = 1,
                                                overflow = TextOverflow.Ellipsis,
                                            )
                                            Text(
                                                text = reason,
                                                style = MaterialTheme.typography.labelSmall,
                                                color = colors.onSurfaceVariant,
                                            )
                                        }
                                    }
                                }
                            }
                        }
                    }

                    is MdBlock.Blockquote -> {
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .height(IntrinsicSize.Min)
                                .padding(vertical = 4.dp),
                        ) {
                            Box(
                                modifier = Modifier
                                    .width(3.dp)
                                    .fillMaxHeight()
                                    .clip(CircleShape)
                                    .background(colors.primary),
                            )
                            Spacer(modifier = Modifier.width(14.dp))
                            Text(
                                text = buildInlineMarkdown(
                                    block.text,
                                    colors.onSurfaceVariant,
                                    colors.primary,
                                    colors.primaryContainer,
                                ),
                                style = MaterialTheme.typography.bodyLarge.copy(
                                    fontStyle = FontStyle.Italic,
                                    lineHeight = 24.sp,
                                ),
                                color = colors.onSurfaceVariant,
                                modifier = Modifier
                                    .weight(1f)
                                    .padding(vertical = 2.dp),
                            )
                        }
                    }

                    is MdBlock.CodeBlock -> {
                        CodeBlockCard(
                            language = block.language,
                            code = block.code,
                            orbit = orbit,
                            onCopy = { onCopyCode(block.code) },
                        )
                    }
                }
            }
        }
    }

    if (wrapInSelectionContainer) {
        SelectionContainer(modifier = modifier.fillMaxWidth()) {
            previewColumn()
        }
    } else {
        Box(modifier = modifier.fillMaxWidth()) {
            previewColumn()
        }
    }
}

@Composable
private fun CodeBlockCard(
    language: String,
    code: String,
    orbit: OrbitExtendedColors,
    onCopy: () -> Unit,
) {
    val colors = MaterialTheme.colorScheme
    val highlighted = remember(code, orbit, colors.onSurface) {
        highlightCodeBlock(code, colors.onSurface, orbit)
    }
    var copied by remember(code) { mutableStateOf(false) }
    LaunchedEffect(copied) {
        if (copied) {
            delay(1_600)
            copied = false
        }
    }
    val copyCorner by animateDpAsState(
        targetValue = if (copied) 10.dp else 18.dp,
        animationSpec = MaterialTheme.motionScheme.fastSpatialSpec(),
        label = "codeCopyCorner",
    )
    val copyBg by animateColorAsState(
        targetValue = if (copied) colors.primaryContainer else colors.surfaceContainerHigh,
        animationSpec = tween(180),
        label = "codeCopyBg",
    )
    val copyFg by animateColorAsState(
        targetValue = if (copied) colors.onPrimaryContainer else colors.onSurface,
        animationSpec = tween(180),
        label = "codeCopyFg",
    )

    Surface(
        modifier = Modifier
            .fillMaxWidth()
            .padding(vertical = 4.dp),
        shape = RoundedCornerShape(20.dp),
        color = colors.surfaceContainer,
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(6.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            DisableSelection {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(start = 6.dp, end = 4.dp, top = 2.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    Surface(
                        shape = CircleShape,
                        color = colors.surfaceContainerHigh,
                        contentColor = colors.onSurfaceVariant,
                    ) {
                        Row(
                            modifier = Modifier.padding(horizontal = 10.dp, vertical = 5.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(5.dp),
                        ) {
                            Icon(
                                imageVector = Icons.Outlined.Code,
                                contentDescription = null,
                                tint = colors.primary,
                                modifier = Modifier.size(14.dp),
                            )
                            Text(
                                text = language.trim().ifBlank { "Code" },
                                fontFamily = DmMonoFamily,
                                fontSize = 11.5.sp,
                                fontWeight = FontWeight.Medium,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                    }
                    Surface(
                        onClick = {
                            copied = true
                            onCopy()
                        },
                        shape = RoundedCornerShape(copyCorner),
                        color = copyBg,
                        contentColor = copyFg,
                    ) {
                        Row(
                            modifier = Modifier.padding(horizontal = 12.dp, vertical = 6.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(5.dp),
                        ) {
                            Icon(
                                imageVector = if (copied) Icons.Rounded.Check else Icons.Rounded.ContentCopy,
                                contentDescription = if (copied) "Copied code" else "Copy code",
                                modifier = Modifier.size(15.dp),
                            )
                            Text(
                                text = if (copied) "Copied" else "Copy",
                                style = MaterialTheme.typography.labelMedium,
                                fontWeight = FontWeight.SemiBold,
                                maxLines = 1,
                            )
                        }
                    }
                }
            }
            Surface(
                modifier = Modifier.fillMaxWidth(),
                shape = RoundedCornerShape(15.dp),
                color = colors.surfaceContainerLowest,
            ) {
                Box(
                    modifier = Modifier
                        .fillMaxWidth()
                        .horizontalScroll(rememberScrollState())
                        .padding(horizontal = 14.dp, vertical = 12.dp),
                ) {
                    Text(
                        text = highlighted,
                        fontFamily = DmMonoFamily,
                        fontSize = 13.5.sp,
                        lineHeight = 22.sp,
                    )
                }
            }
        }
    }
}

private fun buildInlineMarkdown(
    text: String,
    baseColor: Color,
    accent: Color,
    codeBg: Color,
    strikeAll: Boolean = false,
): AnnotatedString = buildAnnotatedString {
    val baseDecoration = if (strikeAll) TextDecoration.LineThrough else null
    var i = 0
    while (i < text.length) {
        when {
            text.startsWith("**", i) -> {
                val close = text.indexOf("**", i + 2)
                if (close > i + 2) {
                    withStyle(
                        SpanStyle(
                            fontWeight = FontWeight.Bold,
                            color = baseColor,
                            textDecoration = baseDecoration,
                        )
                    ) {
                        append(text.substring(i + 2, close))
                    }
                    i = close + 2
                } else {
                    append("**")
                    i += 2
                }
            }

            text.startsWith("~~", i) -> {
                val close = text.indexOf("~~", i + 2)
                if (close > i + 2) {
                    withStyle(
                        SpanStyle(
                            color = baseColor.copy(alpha = 0.72f),
                            textDecoration = TextDecoration.LineThrough,
                        )
                    ) {
                        append(text.substring(i + 2, close))
                    }
                    i = close + 2
                } else {
                    append("~~")
                    i += 2
                }
            }

            text[i] == '`' -> {
                val close = text.indexOf('`', i + 1)
                if (close > i + 1) {
                    withStyle(
                        SpanStyle(
                            fontFamily = DmMonoFamily,
                            fontSize = 14.sp,
                            color = accent,
                            background = codeBg,
                            textDecoration = baseDecoration,
                        )
                    ) {
                        append(" ${text.substring(i + 1, close)} ")
                    }
                    i = close + 1
                } else {
                    append('`')
                    i++
                }
            }

            text[i] == '*' && !text.startsWith("**", i) -> {
                val close = findSingleAsteriskClose(text, i + 1)
                if (close > i + 1) {
                    withStyle(
                        SpanStyle(
                            fontStyle = FontStyle.Italic,
                            color = baseColor,
                            textDecoration = baseDecoration,
                        )
                    ) {
                        append(text.substring(i + 1, close))
                    }
                    i = close + 1
                } else {
                    append('*')
                    i++
                }
            }

            else -> {
                withStyle(SpanStyle(color = baseColor, textDecoration = baseDecoration)) {
                    append(text[i])
                }
                i++
            }
        }
    }
}

private fun findSingleAsteriskClose(text: String, start: Int): Int {
    var idx = start
    while (idx < text.length) {
        if (text[idx] == '*') {
            val prevStar = idx > 0 && text[idx - 1] == '*'
            val nextStar = idx + 1 < text.length && text[idx + 1] == '*'
            if (!prevStar && !nextStar) return idx
        }
        idx++
    }
    return -1
}

private val CODE_COMMANDS = setOf(
    "fn", "let", "mut", "pub", "use", "struct", "enum", "impl", "async", "await", "return",
    "fun", "val", "var", "class", "object", "if", "else", "when", "for", "while",
    "hyprctl", "cargo", "git", "sudo", "adb", "aeronote", "const", "def", "import",
)

private fun highlightCodeBlock(
    code: String,
    baseColor: Color,
    orbit: OrbitExtendedColors,
): AnnotatedString = buildAnnotatedString {
    val lines = code.lines()
    lines.forEachIndexed { lineIdx, line ->
        val trimmed = line.trimStart()
        if (trimmed.startsWith("//") || trimmed.startsWith("#")) {
            withStyle(SpanStyle(color = orbit.tileMuted)) {
                append(line)
            }
        } else {
            var i = 0
            while (i < line.length) {
                val ch = line[i]
                when {
                    ch == '"' || ch == '\'' -> {
                        val end = (line.indexOf(ch, i + 1)).let { if (it < 0) line.length else it + 1 }
                        withStyle(SpanStyle(color = orbit.codeValue)) {
                            append(line.substring(i, end))
                        }
                        i = end
                    }
                    ch.isLetter() || ch == '_' -> {
                        var j = i
                        while (j < line.length && (line[j].isLetterOrDigit() || line[j] == '_' || line[j] == '-')) {
                            j++
                        }
                        val word = line.substring(i, j)
                        val isKey = j < line.length && line[j] == ':' && !line.startsWith("://", j)
                        val color = when {
                            isKey -> orbit.codeKey
                            word in CODE_COMMANDS -> orbit.codeCommand
                            word.first().isUpperCase() -> orbit.codeIdentifier
                            else -> baseColor
                        }
                        withStyle(SpanStyle(color = color)) { append(word) }
                        i = j
                    }
                    ch.isDigit() -> {
                        var j = i
                        while (j < line.length && (line[j].isDigit() || line[j] == '.')) j++
                        withStyle(SpanStyle(color = orbit.codeValue)) {
                            append(line.substring(i, j))
                        }
                        i = j
                    }
                    else -> {
                        withStyle(SpanStyle(color = baseColor)) { append(ch) }
                        i++
                    }
                }
            }
        }
        if (lineIdx < lines.lastIndex) append('\n')
    }
}
