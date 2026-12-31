package app.aeronote

import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import app.aeronote.ui.components.MarkdownFormatAction
import app.aeronote.ui.components.applyMarkdownFormat
import app.aeronote.ui.components.detectActiveFormats
import app.aeronote.ui.components.handleListContinuationOnEnter
import app.aeronote.ui.components.parseOrderedPrefix
import app.aeronote.ui.state.formatNoteToast
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class MarkdownToolbarTest {

    private fun simulateEnter(text: String, cursor: Int): TextFieldValue {
        val prev = TextFieldValue(text = text, selection = TextRange(cursor))
        val rawNext = TextFieldValue(
            text = text.substring(0, cursor) + "\n" + text.substring(cursor),
            selection = TextRange(cursor + 1),
        )
        return handleListContinuationOnEnter(prev, rawNext)
    }

    @Test
    fun parseOrderedPrefix_parsesValidAndRejectsInvalid() {
        assertEquals(1L to 3, parseOrderedPrefix("1. First"))
        assertEquals(42L to 4, parseOrderedPrefix("42. Answer"))
        assertNull(parseOrderedPrefix("1.NoSpace"))
        assertNull(parseOrderedPrefix(". Nope"))
        assertNull(parseOrderedPrefix("- Bullet"))
    }

    @Test
    fun numberedList_toggleApplyAndRemove() {
        val initial = TextFieldValue("Milk\nEggs\nBread", TextRange(0, 15))
        val numbered = applyMarkdownFormat(initial, MarkdownFormatAction.NumberedList)
        assertEquals("1. Milk\n2. Eggs\n3. Bread", numbered.text)

        val unnumbered = applyMarkdownFormat(
            numbered,
            MarkdownFormatAction.NumberedList,
        )
        assertEquals("Milk\nEggs\nBread", unnumbered.text)
    }

    @Test
    fun numberedList_continuesPreviousLineNumber() {
        val initial = TextFieldValue("1. First\nSecond", TextRange(15))
        val formatted = applyMarkdownFormat(initial, MarkdownFormatAction.NumberedList)
        assertEquals("1. First\n2. Second", formatted.text)
    }

    @Test
    fun enterOnNumberedItem_incrementsNumber() {
        val res = simulateEnter("1. First", 8)
        assertEquals("1. First\n2. ", res.text)
        assertEquals(TextRange(12), res.selection)
    }

    @Test
    fun enterMidNumberedList_insertsAndRenumbersSubsequentItems() {
        val text = "1. One\n2. Two\n3. Three"
        val res = simulateEnter(text, 6) // end of "1. One"
        assertEquals("1. One\n2. \n3. Two\n4. Three", res.text)
        assertEquals(TextRange(10), res.selection)
    }

    @Test
    fun enterOnEmptyNumberedItem_exitsList() {
        val text = "1. One\n2. "
        val res = simulateEnter(text, text.length)
        assertEquals("1. One\n", res.text)
        assertEquals(TextRange(7), res.selection)
    }

    @Test
    fun enterOnBulletAndChecklist_continuesAndExits() {
        val bullet = simulateEnter("- Buy milk", 10)
        assertEquals("- Buy milk\n- ", bullet.text)
        assertEquals(TextRange(13), bullet.selection)

        val bulletExit = simulateEnter("- Buy milk\n- ", 13)
        assertEquals("- Buy milk\n", bulletExit.text)
        assertEquals(TextRange(11), bulletExit.selection)

        val check = simulateEnter("- [x] Done task", 15)
        assertEquals("- [x] Done task\n- [ ] ", check.text)
        assertEquals(TextRange(22), check.selection)

        val checkExit = simulateEnter("- [x] Done task\n- [ ] ", 22)
        assertEquals("- [x] Done task\n", checkExit.text)
        assertEquals(TextRange(16), checkExit.selection)
    }

    @Test
    fun allTenFormatActions_workAsExpected() {
        val word = TextFieldValue("hello", TextRange(0, 5))
        assertEquals("# hello", applyMarkdownFormat(word, MarkdownFormatAction.H1).text)
        assertEquals("## hello", applyMarkdownFormat(word, MarkdownFormatAction.H2).text)
        assertEquals("**hello**", applyMarkdownFormat(word, MarkdownFormatAction.Bold).text)
        assertEquals("*hello*", applyMarkdownFormat(word, MarkdownFormatAction.Italic).text)
        assertEquals("~~hello~~", applyMarkdownFormat(word, MarkdownFormatAction.Strike).text)
        assertEquals("- hello", applyMarkdownFormat(word, MarkdownFormatAction.Bullet).text)
        assertEquals("1. hello", applyMarkdownFormat(word, MarkdownFormatAction.NumberedList).text)
        assertEquals("- [ ] hello", applyMarkdownFormat(word, MarkdownFormatAction.Checklist).text)
        assertEquals("```\nhello\n```", applyMarkdownFormat(word, MarkdownFormatAction.CodeBlock).text)
        assertEquals("> hello", applyMarkdownFormat(word, MarkdownFormatAction.Quote).text)
    }

    @Test
    fun codeBlock_alwaysTogglesFencedBlocksAndDetectsOnlyFences() {
        val wrapped = applyMarkdownFormat(TextFieldValue("cargo test", TextRange(0, 10)), MarkdownFormatAction.CodeBlock)
        assertEquals("```\ncargo test\n```", wrapped.text)
        assertEquals(TextRange(4, 14), wrapped.selection)

        val unwrapped = applyMarkdownFormat(wrapped, MarkdownFormatAction.CodeBlock)
        assertEquals("cargo test", unwrapped.text)
        assertEquals(TextRange(0, 10), unwrapped.selection)

        val inserted = applyMarkdownFormat(TextFieldValue("run ", TextRange(4)), MarkdownFormatAction.CodeBlock)
        assertEquals("run \n```\n\n```", inserted.text)
        assertEquals(TextRange(9), inserted.selection)

        assertEquals(setOf(MarkdownFormatAction.CodeBlock), detectActiveFormats(wrapped.text, TextRange(6)))
        assertEquals(emptySet<MarkdownFormatAction>(), detectActiveFormats("inline `code` here", TextRange(9)))
    }

    @Test
    fun formatNoteToast_includesTitleTruncatesSafelyAndFallsBackWhenUntitled() {
        assertEquals(
            "\"Meeting notes\" moved to Archive",
            formatNoteToast("Meeting notes", "moved to Archive"),
        )
        assertEquals(
            "\"hadal 0.6.0\" archived",
            formatNoteToast("hadal 0.6.0", "archived"),
        )
        assertEquals(
            "Note was deleted",
            formatNoteToast("   ", "was deleted"),
        )
        assertEquals(
            "\"Quarterly infrastru…\" moved to Archive",
            formatNoteToast("Quarterly infrastructure roadmap notes", "moved to Archive", maxTitleChars = 20),
        )
    }

    @Test
    fun detectActiveFormats_reflectsCursorLineAndInlineMarkers() {
        val h1Bold = detectActiveFormats("# Title **bold**", TextRange(12))
        assertEquals(setOf(MarkdownFormatAction.H1, MarkdownFormatAction.Bold), h1Bold)

        val plain = detectActiveFormats("plain text", TextRange(3))
        assertEquals(emptySet<MarkdownFormatAction>(), plain)

        val numItalic = detectActiveFormats("2. *ital*", TextRange(6))
        assertEquals(setOf(MarkdownFormatAction.NumberedList, MarkdownFormatAction.Italic), numItalic)
    }

    @Test
    fun listConversionsKeepSelectionAndDirectionAcrossEveryPair() {
        val actions = listOf(MarkdownFormatAction.NumberedList, MarkdownFormatAction.Bullet,
            MarkdownFormatAction.Checklist, MarkdownFormatAction.H1, MarkdownFormatAction.H2, MarkdownFormatAction.Quote)
        val plain = "  Αθήνα 🌿\n\n  κόσμος\n"
        for (from in actions) for (to in actions) {
            val input = TextFieldValue(plain + "untouched", TextRange(plain.length, 0))
            val first = applyMarkdownFormat(input, from)
            val second = applyMarkdownFormat(first, to)
            val expected = if (from == to) input else applyMarkdownFormat(input, to)
            assertEquals("$from to $to", expected, second)
            assertEquals(TextRange(second.text.indexOf("untouched"), 0), second.selection)
        }
    }

    @Test
    fun checkedItemsAndPartialSelectionSurvivePrefixChanges() {
        val original = "- [x] Hello\n- [ ] World"
        val result = applyMarkdownFormat(TextFieldValue(original, TextRange(8, original.length - 1)), MarkdownFormatAction.Bullet)
        assertEquals("- Hello\n- World", result.text)
        assertEquals("llo\n- Worl", result.text.substring(result.selection.min, result.selection.max))
    }
}
