package app.aeronote.ui.components

import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue

enum class MarkdownFormatAction {
    H1,
    H2,
    Bold,
    Italic,
    Strike,
    Bullet,
    NumberedList,
    Checklist,
    CodeBlock,
    Quote,
}

val TEXT_STYLE_FORMAT_ACTIONS = setOf(
    MarkdownFormatAction.H1,
    MarkdownFormatAction.H2,
    MarkdownFormatAction.Bold,
    MarkdownFormatAction.Italic,
    MarkdownFormatAction.Strike,
)

/**
 * Inspects the current cursor/selection context to dynamically highlight active toolbar controls.
 */
fun detectActiveFormats(text: String, selection: TextRange): Set<MarkdownFormatAction> {
    val active = mutableSetOf<MarkdownFormatAction>()
    val start = selection.min.coerceIn(0, text.length)
    val end = selection.max.coerceIn(0, text.length)

    val lineStart = text.lastIndexOf('\n', (start - 1).coerceAtLeast(0))
        .let { if (it < 0 || start == 0) 0 else it + 1 }
    val lineEnd = text.indexOf('\n', end).let { if (it < 0) text.length else it }
    val line = text.substring(lineStart, lineEnd)
    val trimmed = line.trimStart(' ', '\t')

    // Check if inside a fenced code block
    var inFence = false
    if (lineStart > 0) {
        for (prevLine in text.substring(0, lineStart).lines()) {
            if (prevLine.trimStart().startsWith("```")) {
                inFence = !inFence
            }
        }
    }
    if (inFence || trimmed.startsWith("```")) {
        active.add(MarkdownFormatAction.CodeBlock)
        return active
    }

    when {
        trimmed.startsWith("## ") && !trimmed.startsWith("### ") -> active.add(MarkdownFormatAction.H2)
        trimmed.startsWith("# ") && !trimmed.startsWith("## ") -> active.add(MarkdownFormatAction.H1)
        trimmed.startsWith("- [ ] ") || trimmed.startsWith("- [x] ") || trimmed.startsWith("- [X] ") ||
            trimmed.startsWith("* [ ] ") || trimmed.startsWith("* [x] ") || trimmed.startsWith("* [X] ") ->
            active.add(MarkdownFormatAction.Checklist)
        parseOrderedPrefix(trimmed) != null -> active.add(MarkdownFormatAction.NumberedList)
        trimmed.startsWith("- ") || trimmed.startsWith("* ") -> active.add(MarkdownFormatAction.Bullet)
        trimmed.startsWith("> ") || trimmed == ">" -> active.add(MarkdownFormatAction.Quote)
    }

    val relStart = (start - lineStart).coerceIn(0, line.length)
    val relEnd = (end - lineStart).coerceIn(relStart, line.length)
    if (isWrappedInPair(line, relStart, relEnd, "**")) active.add(MarkdownFormatAction.Bold)
    if (isWrappedInPair(line, relStart, relEnd, "~~")) active.add(MarkdownFormatAction.Strike)
    if (isWrappedInSingleAsterisk(line, relStart, relEnd)) active.add(MarkdownFormatAction.Italic)
    return active
}

private fun isWrappedInPair(line: String, start: Int, end: Int, marker: String): Boolean {
    val mLen = marker.length
    if (start >= mLen && end + mLen <= line.length &&
        line.substring(start - mLen, start) == marker &&
        line.substring(end, end + mLen) == marker
    ) return true
    if (end - start >= mLen * 2 &&
        line.substring(start, end).startsWith(marker) &&
        line.substring(start, end).endsWith(marker)
    ) return true
    val before = countSubstring(line, 0, start, marker)
    val after = countSubstring(line, end, line.length, marker)
    return before % 2 == 1 && after > 0
}

private fun countSubstring(text: String, from: Int, to: Int, needle: String): Int {
    var count = 0
    var idx = from
    while (idx + needle.length <= to) {
        if (text.regionMatches(idx, needle, 0, needle.length)) {
            count++
            idx += needle.length
        } else {
            idx++
        }
    }
    return count
}

private fun isWrappedInSingleAsterisk(line: String, start: Int, end: Int): Boolean {
    fun isSingle(i: Int): Boolean =
        i in line.indices && line[i] == '*' &&
            (i == 0 || line[i - 1] != '*') &&
            (i + 1 >= line.length || line[i + 1] != '*')

    if (start >= 1 && isSingle(start - 1) && isSingle(end)) return true
    val before = (0 until start).count { isSingle(it) }
    val after = (end until line.length).count { isSingle(it) }
    return before % 2 == 1 && after > 0
}

/**
 * Parses an ordered list prefix (`"1. "`, `"12. "`, etc.) at the start of [line].
 * Returns `(number, prefixLength)` or `null`.
 */
fun parseOrderedPrefix(line: String): Pair<Long, Int>? {
    var digits = 0
    while (digits < line.length && line[digits].isDigit()) {
        digits++
    }
    if (digits == 0 || digits + 2 > line.length) return null
    if (line[digits] != '.' || line[digits + 1] != ' ') return null
    val num = line.substring(0, digits).toLongOrNull() ?: return null
    return num to (digits + 2)
}

/**
 * Applies a formatting action cleanly to a [TextFieldValue], matching desktop `markdown.rs`
 * toggle/unwrap/numbering behavior and keeping cursor/selection ergonomic on touch screens.
 */
fun applyMarkdownFormat(
    value: TextFieldValue,
    action: MarkdownFormatAction,
): TextFieldValue {
    val text = value.text
    val start = value.selection.min.coerceIn(0, text.length)
    val end = value.selection.max.coerceIn(0, text.length)

    val result = when (action) {
        MarkdownFormatAction.Bold -> toggleInlineWrap(text, start, end, "**")
        MarkdownFormatAction.Italic -> toggleInlineWrap(text, start, end, "*")
        MarkdownFormatAction.Strike -> toggleInlineWrap(text, start, end, "~~")
        MarkdownFormatAction.CodeBlock -> toggleCodeFormat(text, start, end)
        else -> transformLines(text, start, end, action)
    }
    return if (value.selection.reversed) {
        result.copy(selection = TextRange(result.selection.end, result.selection.start))
    } else result
}

/**
 * Intercepts a single Enter (`\n`) insertion inside a numbered list, bullet list, or checklist:
 * - On a non-empty list item, inserts the next marker (`(N+1). `, `- `, or `- [ ] `) and
 *   automatically renumbers consecutive subsequent numbered items when inserting mid-list.
 * - On an empty list item (just `"2. "`, `"- "`, or `"- [ ] "`), removes the marker cleanly
 *   to exit the list.
 *
 * Returns [next] unchanged for any edit that isn't a single newline press on a list line.
 */
fun handleListContinuationOnEnter(
    prev: TextFieldValue,
    next: TextFieldValue,
): TextFieldValue {
    val prevStart = prev.selection.min.coerceIn(0, prev.text.length)
    val prevEnd = prev.selection.max.coerceIn(0, prev.text.length)

    // Only intercept an exact single-newline insertion from Enter.
    val expected = prev.text.substring(0, prevStart) + "\n" + prev.text.substring(prevEnd)
    if (next.text != expected || next.selection != TextRange(prevStart + 1)) {
        return next
    }
    if (prev.text.substring(prevStart, prevEnd).contains('\n')) {
        return next
    }

    val lineStart = prev.text.lastIndexOf('\n', (prevStart - 1).coerceAtLeast(0))
        .let { if (it < 0 || prevStart == 0) 0 else it + 1 }
    val lineEnd = prev.text.indexOf('\n', prevEnd).let { if (it < 0) prev.text.length else it }
    val line = prev.text.substring(lineStart, lineEnd)
    val indentLen = line.indexOfFirst { it != ' ' && it != '\t' }.let { if (it < 0) line.length else it }
    val indent = line.substring(0, indentLen)
    val trimmed = line.substring(indentLen)

    // Detect list marker kind: (markerLen, nextMarker, orderedNextNum)
    val checklistMarker = when {
        trimmed.startsWith("- [ ] ") || trimmed.startsWith("- [x] ") || trimmed.startsWith("- [X] ") -> "- [ ] "
        trimmed.startsWith("* [ ] ") || trimmed.startsWith("* [x] ") || trimmed.startsWith("* [X] ") -> "* [ ] "
        else -> null
    }
    val ordered = if (checklistMarker == null) parseOrderedPrefix(trimmed) else null
    val bulletChar = when {
        checklistMarker != null || ordered != null -> null
        trimmed.startsWith("- ") -> '-'
        trimmed.startsWith("* ") -> '*'
        else -> null
    }

    val markerLen: Int
    val nextMarker: String
    val orderedNextNum: Long?

    when {
        checklistMarker != null -> {
            markerLen = 6
            nextMarker = checklistMarker
            orderedNextNum = null
        }
        ordered != null -> {
            markerLen = ordered.second
            val nextNum = ordered.first + 1
            nextMarker = "$nextNum. "
            orderedNextNum = nextNum
        }
        bulletChar != null -> {
            markerLen = 2
            nextMarker = "$bulletChar "
            orderedNextNum = null
        }
        else -> return next
    }

    val contentStart = lineStart + indentLen + markerLen
    if (prevStart < contentStart) {
        return next
    }

    val itemText = trimmed.substring(markerLen)
    // Pressing Enter on an empty list item exits the list cleanly by stripping the marker.
    if (itemText.trim().isEmpty()) {
        val updated = prev.text.substring(0, lineStart) + prev.text.substring(lineEnd)
        return TextFieldValue(text = updated, selection = TextRange(lineStart))
    }

    val beforeCursor = prev.text.substring(lineStart, prevStart)
    val afterCursor = prev.text.substring(prevEnd, lineEnd)
    val newLinePrefix = "$indent$nextMarker"
    val insertedTwoLines = "$beforeCursor\n$newLinePrefix$afterCursor"
    val newCursor = lineStart + beforeCursor.length + 1 + newLinePrefix.length

    val tail = prev.text.substring(lineEnd)
    val renumberedTail = if (orderedNextNum != null && tail.startsWith("\n")) {
        renumberSubsequentOrderedLines(tail.substring(1), indent, orderedNextNum + 1)
            .let { "\n$it" }
    } else {
        tail
    }

    val updated = prev.text.substring(0, lineStart) + insertedTwoLines + renumberedTail
    return TextFieldValue(text = updated, selection = TextRange(newCursor))
}

private fun renumberSubsequentOrderedLines(
    afterFirstNewline: String,
    indent: String,
    startingNum: Long,
): String {
    val lines = afterFirstNewline.split('\n').toMutableList()
    var expected = startingNum
    for (i in lines.indices) {
        val l = lines[i]
        if (!l.startsWith(indent)) break
        val rest = l.substring(indent.length)
        val parsed = parseOrderedPrefix(rest) ?: break
        lines[i] = "$indent$expected. ${rest.substring(parsed.second)}"
        expected++
    }
    return lines.joinToString("\n")
}

private fun transformLines(
    text: String, start: Int, end: Int, action: MarkdownFormatAction,
): TextFieldValue {
    val first = text.lastIndexOf('\n', start - 1) + 1
    // A selection ending at column zero excludes the following line.
    val last = text.indexOf('\n', if (end > start) end - 1 else end)
        .let { if (it < 0) text.length else it }
    val lines = text.substring(first, last).split('\n')
    val check = Regex("""^[-*] \[[ xX]] """)
    val prefixes = listOf("### ", "## ", "# ", "- ", "* ", "> ")
    fun marker(line: String): String {
        check.find(line)?.let { return it.value }
        parseOrderedPrefix(line)?.let { return line.take(it.second) }
        return prefixes.firstOrNull { line.startsWith(it) }.orEmpty()
    }
    fun matches(prefix: String) = when (action) {
        MarkdownFormatAction.Checklist -> check.matches(prefix)
        MarkdownFormatAction.Bullet -> prefix == "- " || prefix == "* "
        MarkdownFormatAction.NumberedList -> parseOrderedPrefix(prefix) != null
        MarkdownFormatAction.Quote -> prefix == "> "
        MarkdownFormatAction.H1 -> prefix == "# "
        MarkdownFormatAction.H2 -> prefix == "## "
        else -> false
    }
    val nonBlank = lines.filter(String::isNotBlank)
    val remove = nonBlank.isNotEmpty() && nonBlank.all { matches(marker(it.trimStart())) }
    val previous = text.substring(0, (first - 1).coerceAtLeast(0)).substringAfterLast('\n')
    var number = (parseOrderedPrefix(previous.trimStart())?.first ?: 0L) + 1
    var offset = first
    var mappedStart = start
    var mappedEnd = end
    val replacement = lines.joinToString("\n") { line ->
        val content = line.trimStart()
        val indent = line.length - content.length
        val old = marker(content)
        val new = when {
            remove || (line.isBlank() && nonBlank.isNotEmpty()) -> ""
            action == MarkdownFormatAction.NumberedList -> "${number++}. "
            matches(old) -> old
            action == MarkdownFormatAction.Bullet -> "- "
            action == MarkdownFormatAction.Checklist -> "- [ ] "
            action == MarkdownFormatAction.H1 -> "# "
            action == MarkdownFormatAction.H2 -> "## "
            else -> "> "
        }
        val at = offset + indent
        fun shift(pos: Int): Int = when {
            pos < at || (pos == at && start != end) -> 0
            pos <= at + old.length -> at + new.length - pos
            else -> new.length - old.length
        }
        mappedStart += shift(start)
        mappedEnd += shift(end)
        offset += line.length + 1
        line.take(indent) + new + content.drop(old.length)
    }
    return TextFieldValue(text.replaceRange(first, last, replacement), TextRange(mappedStart, mappedEnd))
}

private fun toggleInlineWrap(
    text: String,
    start: Int,
    end: Int,
    marker: String,
): TextFieldValue {
    val mLen = marker.length
    if (start == end) {
        val updated = text.substring(0, start) + marker + marker + text.substring(end)
        return TextFieldValue(text = updated, selection = TextRange(start + mLen))
    }

    // Unwrap if surrounding text already has the marker
    if (start >= mLen && end + mLen <= text.length &&
        text.substring(start - mLen, start) == marker &&
        text.substring(end, end + mLen) == marker
    ) {
        val updated = text.substring(0, start - mLen) +
            text.substring(start, end) +
            text.substring(end + mLen)
        return TextFieldValue(text = updated, selection = TextRange(start - mLen, end - mLen))
    }

    val selected = text.substring(start, end)
    if (selected.startsWith(marker) && selected.endsWith(marker) && selected.length >= mLen * 2) {
        val inner = selected.substring(mLen, selected.length - mLen)
        val updated = text.substring(0, start) + inner + text.substring(end)
        return TextFieldValue(text = updated, selection = TextRange(start, start + inner.length))
    }

    val updated = text.substring(0, start) + marker + selected + marker + text.substring(end)
    return TextFieldValue(text = updated, selection = TextRange(start + mLen, end + mLen))
}

private data class EnclosingCodeFence(
    val openStart: Int,
    val bodyStart: Int,
    val bodyEnd: Int,
    val closeEnd: Int,
)

private fun findEnclosingCodeFence(text: String, start: Int, end: Int): EnclosingCodeFence? {
    var pos = 0
    var openStart = -1
    var bodyStart = -1
    while (pos <= text.length) {
        val nl = text.indexOf('\n', pos).let { if (it < 0) text.length else it }
        val trimmed = text.substring(pos, nl).trimStart(' ', '\t')
        if (trimmed.startsWith("```")) {
            if (openStart >= 0) {
                val closeEnd = nl
                val bodyEnd = if (pos > bodyStart && text[pos - 1] == '\n') pos - 1 else maxOf(pos, bodyStart)
                if (start >= openStart && end <= closeEnd) {
                    return EnclosingCodeFence(openStart, bodyStart, bodyEnd, closeEnd)
                }
                openStart = -1
                bodyStart = -1
            } else {
                openStart = pos
                bodyStart = if (nl < text.length) nl + 1 else nl
            }
        }
        if (nl >= text.length) break
        pos = nl + 1
    }
    return null
}

private fun toggleCodeFormat(text: String, start: Int, end: Int): TextFieldValue {
    val fence = findEnclosingCodeFence(text, start, end)
    if (fence != null) {
        val inner = if (fence.bodyEnd > fence.bodyStart) text.substring(fence.bodyStart, fence.bodyEnd) else ""
        if (inner.isEmpty()) {
            val updated = text.substring(0, fence.openStart) + text.substring(fence.closeEnd)
            return TextFieldValue(text = updated, selection = TextRange(fence.openStart))
        }
        val updated = text.substring(0, fence.openStart) + inner + text.substring(fence.closeEnd)
        val mappedStart = (start - fence.bodyStart).coerceIn(0, inner.length) + fence.openStart
        val mappedEnd = (end - fence.bodyStart).coerceIn(0, inner.length) + fence.openStart
        return TextFieldValue(
            text = updated,
            selection = TextRange(mappedStart, maxOf(mappedStart, mappedEnd)),
        )
    }

    if (start < end) {
        val selected = text.substring(start, end)
        val needLeadingNl = start > 0 && text[start - 1] != '\n'
        val needTrailingNl = end < text.length && text[end] != '\n'
        val prefix = if (needLeadingNl) "\n```\n" else "```\n"
        val suffix = if (needTrailingNl) "\n```\n" else "\n```"
        val updated = text.substring(0, start) + prefix + selected + suffix + text.substring(end)
        val newStart = start + prefix.length
        return TextFieldValue(text = updated, selection = TextRange(newStart, newStart + selected.length))
    }

    val lineStart = text.lastIndexOf('\n', (start - 1).coerceAtLeast(0))
        .let { if (it < 0 || start == 0) 0 else it + 1 }
    val lineEnd = text.indexOf('\n', start).let { if (it < 0) text.length else it }
    if (text.substring(lineStart, lineEnd).isBlank()) {
        val updated = text.substring(0, lineStart) + "```\n\n```" + text.substring(lineEnd)
        return TextFieldValue(text = updated, selection = TextRange(lineStart + 4))
    }

    val needLeadingNl = start > 0 && text[start - 1] != '\n'
    val needTrailingNl = start < text.length && text[start] != '\n'
    val prefix = if (needLeadingNl) "\n```\n" else "```\n"
    val suffix = if (needTrailingNl) "\n```\n" else "\n```"
    val updated = text.substring(0, start) + prefix + suffix + text.substring(start)
    return TextFieldValue(text = updated, selection = TextRange(start + prefix.length))
}
