use std::ops::Range;

use gpui::{
    Context, FontStyle, FontWeight, HighlightStyle, SharedString, StrikethroughStyle, Window,
};
use gpui_component::input::{
    EditorState, FoldRange, HighlightStyleResolver, InputEdit, InputHighlighter, Rope,
};

use crate::theme::OrbitTheme;

/// Markdown formatting action triggered from the `.fmt` strip or compact Floating Toolbar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormatAction {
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

/// Minimal byte-range edit produced by a Markdown formatting command so `EditorState`
/// preserves scroll offset, caret placement, and native Ctrl+Z undo history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormatEdit {
    /// UTF-8 byte range in the existing document to replace.
    pub replace_range: Range<usize>,
    /// Replacement UTF-8 text.
    pub replacement: String,
    /// Resulting UTF-8 byte selection (or collapsed caret when `start == end`).
    pub new_selection: Range<usize>,
}

/// Active formatting states detected at the current cursor / selection.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)]
pub struct ActiveFormats {
    pub h1: bool,
    pub h2: bool,
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    pub bullet: bool,
    pub numbered: bool,
    pub checklist: bool,
    pub code: bool,
    pub quote: bool,
}

impl ActiveFormats {
    #[must_use]
    pub const fn any_text_style(self) -> bool {
        self.h1 || self.h2 || self.bold || self.italic || self.strike
    }

    #[must_use]
    pub const fn is_active(self, action: FormatAction) -> bool {
        match action {
            FormatAction::H1 => self.h1,
            FormatAction::H2 => self.h2,
            FormatAction::Bold => self.bold,
            FormatAction::Italic => self.italic,
            FormatAction::Strike => self.strike,
            FormatAction::Bullet => self.bullet,
            FormatAction::NumberedList => self.numbered,
            FormatAction::Checklist => self.checklist,
            FormatAction::CodeBlock => self.code,
            FormatAction::Quote => self.quote,
        }
    }
}

/// Inspects the line and inline context at `selection` to highlight active toolbar controls.
#[must_use]
pub fn detect_active_formats(text: &str, selection: Range<usize>) -> ActiveFormats {
    let mut out = ActiveFormats::default();
    let start = clamp_char_boundary(text, selection.start.min(text.len()));
    let end = clamp_char_boundary(text, selection.end.min(text.len())).max(start);

    let line_start = text[..start].rfind('\n').map_or(0, |i| i + 1);
    let line_end = text[end..].find('\n').map_or(text.len(), |i| end + i);
    let line = &text[line_start..line_end];
    let trimmed = line.trim_start_matches([' ', '\t']);

    // Check if inside a fenced code block (odd number of ``` lines strictly before line_start)
    let mut in_fence = false;
    for prev_line in text[..line_start].lines() {
        if prev_line.trim_start().starts_with("```") {
            in_fence = !in_fence;
        }
    }
    if in_fence || trimmed.starts_with("```") {
        out.code = true;
        return out;
    }

    if trimmed.starts_with("## ") && !trimmed.starts_with("### ") {
        out.h2 = true;
    } else if trimmed.starts_with("# ") && !trimmed.starts_with("## ") {
        out.h1 = true;
    } else if trimmed.starts_with("- [ ] ")
        || trimmed.starts_with("- [x] ")
        || trimmed.starts_with("- [X] ")
        || trimmed.starts_with("* [ ] ")
        || trimmed.starts_with("* [x] ")
        || trimmed.starts_with("* [X] ")
    {
        out.checklist = true;
    } else if parse_ordered_prefix(trimmed).is_some() {
        out.numbered = true;
    } else if trimmed.starts_with("- ") || trimmed.starts_with("* ") {
        out.bullet = true;
    } else if trimmed.starts_with("> ") || trimmed == ">" {
        out.quote = true;
    }

    let rel_start = start.saturating_sub(line_start);
    let rel_end = end.saturating_sub(line_start).min(line.len());
    out.bold = is_wrapped_in_pair(line, rel_start, rel_end, "**");
    out.strike = is_wrapped_in_pair(line, rel_start, rel_end, "~~");
    out.italic = is_wrapped_in_single_asterisk(line, rel_start, rel_end);
    out
}

fn is_wrapped_in_pair(line: &str, start: usize, end: usize, marker: &str) -> bool {
    let mlen = marker.len();
    if start >= mlen
        && end + mlen <= line.len()
        && &line[start - mlen..start] == marker
        && &line[end..end + mlen] == marker
    {
        return true;
    }
    if end.saturating_sub(start) >= mlen * 2
        && line[start..end].starts_with(marker)
        && line[start..end].ends_with(marker)
    {
        return true;
    }
    let before = line[..start].matches(marker).count();
    let after = line[end..].matches(marker).count();
    before % 2 == 1 && after > 0
}

fn is_wrapped_in_single_asterisk(line: &str, start: usize, end: usize) -> bool {
    let bytes = line.as_bytes();
    let is_single_at = |idx: usize| -> bool {
        bytes.get(idx) == Some(&b'*')
            && (idx == 0 || bytes.get(idx - 1) != Some(&b'*'))
            && bytes.get(idx + 1) != Some(&b'*')
    };
    if start >= 1 && is_single_at(start - 1) && is_single_at(end) {
        return true;
    }
    let before = (0..start).filter(|&i| is_single_at(i)).count();
    let after = (end..bytes.len()).filter(|&i| is_single_at(i)).count();
    before % 2 == 1 && after > 0
}

/// Computes a smart, toggleable Markdown formatting edit for `action` at `selection`:
/// - Inline (`Bold`, `Italic`, `Strike`): wraps selection (or unwraps if already wrapped),
///   inserts empty paired delimiters with caret centered (`**|**`) when nothing is selected,
///   and removes empty or surrounding delimiters when toggled a second time. Never injects
///   dummy placeholder words like `"bold"`.
/// - Code (`CodeBlock`): always toggles fenced ```` ```\n...\n``` ```` code blocks — wrapping
///   single-line or multi-line selections, inserting a fenced block at the caret, and unwrapping
///   when already inside or selecting a fenced block.
/// - Block (`H1`, `H2`, `Bullet`, `Checklist`, `Quote`): toggles or swaps the line prefix
///   across every line touched by the caret/selection without splitting lines.
#[must_use]
pub fn compute_markdown_format(
    text: &str,
    selection: Range<usize>,
    action: FormatAction,
) -> FormatEdit {
    let start = clamp_char_boundary(text, selection.start.min(text.len()));
    let end = clamp_char_boundary(text, selection.end.min(text.len())).max(start);

    match action {
        FormatAction::Bold => compute_inline_toggle(text, start..end, "**"),
        FormatAction::Italic => compute_inline_toggle(text, start..end, "*"),
        FormatAction::Strike => compute_inline_toggle(text, start..end, "~~"),
        FormatAction::CodeBlock => compute_code_toggle(text, start..end),
        FormatAction::H1 => compute_block_toggle(text, start..end, "# "),
        FormatAction::H2 => compute_block_toggle(text, start..end, "## "),
        FormatAction::Bullet => compute_block_toggle(text, start..end, "- "),
        FormatAction::NumberedList => compute_numbered_list_toggle(text, start..end),
        FormatAction::Checklist => compute_block_toggle(text, start..end, "- [ ] "),
        FormatAction::Quote => compute_block_toggle(text, start..end, "> "),
    }
}

/// Parses an ordered list prefix (`"<digits>. "`) at the start of `s`, returning
/// `(number, prefix_byte_len)`.
#[must_use]
pub fn parse_ordered_prefix(s: &str) -> Option<(u64, usize)> {
    let digits_len = s.bytes().take_while(u8::is_ascii_digit).count();
    if digits_len == 0 || digits_len > 9 {
        return None;
    }
    if s.get(digits_len..digits_len + 2) != Some(". ") {
        return None;
    }
    let num = s[..digits_len].parse::<u64>().ok()?;
    Some((num, digits_len + 2))
}

/// Handles pressing Enter inside a numbered list, bullet list, or checklist line:
/// - On a non-empty list item, inserts a newline with the next marker (`(N+1). `, `- `, or `- [ ] `)
///   and automatically renumbers consecutive subsequent numbered items when inserting mid-list.
/// - On an empty list item (just `"2. "`, `"- "`, or `"- [ ] "`), removes the marker cleanly
///   to exit the list.
///
/// Returns `None` when the current line is not a list item (so default Enter behavior runs).
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn compute_list_enter_edit(text: &str, selection: Range<usize>) -> Option<FormatEdit> {
    let start = clamp_char_boundary(text, selection.start.min(text.len()));
    let end = clamp_char_boundary(text, selection.end.min(text.len())).max(start);

    // Only auto-continue when selection stays within a single line
    if text[start..end].contains('\n') {
        return None;
    }

    let line_start = text[..start].rfind('\n').map_or(0, |i| i + 1);
    let line_end = text[end..].find('\n').map_or(text.len(), |i| end + i);
    let line = &text[line_start..line_end];
    let trimmed = line.trim_start_matches([' ', '\t']);
    let lead = line.len() - trimmed.len();
    let indent = &line[..lead];

    // 1. Checklist (`- [ ] `, `- [x] `, `* [ ] `, ...)
    if let Some(bullet_char) = trimmed
        .strip_prefix("- [")
        .map(|_| '-')
        .or_else(|| trimmed.strip_prefix("* [").map(|_| '*'))
        && trimmed.len() >= 6
        && matches!(trimmed.as_bytes()[3], b' ' | b'x' | b'X')
        && &trimmed.as_bytes()[4..6] == b"] "
    {
        let prefix_end = line_start + lead + 6;
        if start < prefix_end {
            return None;
        }
        let content_after = &line[lead + 6..];
        if start == end && content_after.trim().is_empty() {
            return Some(FormatEdit {
                replace_range: line_start..line_end,
                replacement: String::new(),
                new_selection: line_start..line_start,
            });
        }
        let insertion = format!("\n{indent}{bullet_char} [ ] ");
        let new_caret = start + insertion.len();
        return Some(FormatEdit {
            replace_range: start..end,
            replacement: insertion,
            new_selection: new_caret..new_caret,
        });
    }

    // 2. Numbered list (`1. `, `2. `, ...)
    if let Some((num, prefix_len)) = parse_ordered_prefix(trimmed) {
        let prefix_end = line_start + lead + prefix_len;
        if start < prefix_end {
            return None;
        }
        let content_after = &line[lead + prefix_len..];
        if start == end && content_after.trim().is_empty() {
            return Some(FormatEdit {
                replace_range: line_start..line_end,
                replacement: String::new(),
                new_selection: line_start..line_start,
            });
        }
        let next_num = num.saturating_add(1);
        let inserted_prefix = format!("\n{indent}{next_num}. ");
        let new_caret = start + inserted_prefix.len();

        // Renumber all consecutive subsequent ordered items at the same indent (matches Android)
        let mut replace_end = end;
        let mut replacement = inserted_prefix;
        if line_end < text.len() {
            let mut scan_pos = line_end + 1;
            let mut next_sub_num = next_num.saturating_add(1);
            let mut tail_renumbered = String::new();
            let mut did_renumber = false;
            while scan_pos <= text.len() {
                let next_nl = text[scan_pos..]
                    .find('\n')
                    .map_or(text.len(), |i| scan_pos + i);
                let sub_line = &text[scan_pos..next_nl];
                if let Some(sub_rest) = sub_line.strip_prefix(indent)
                    && let Some((_, sub_plen)) = parse_ordered_prefix(sub_rest)
                {
                    if !did_renumber {
                        // Include text between `end` and `line_end` first
                        tail_renumbered.push_str(&text[end..line_end]);
                        did_renumber = true;
                    }
                    tail_renumbered.push('\n');
                    tail_renumbered.push_str(indent);
                    tail_renumbered.push_str(&next_sub_num.to_string());
                    tail_renumbered.push_str(". ");
                    tail_renumbered.push_str(&sub_rest[sub_plen..]);
                    replace_end = next_nl;
                    next_sub_num = next_sub_num.saturating_add(1);
                    if next_nl >= text.len() {
                        break;
                    }
                    scan_pos = next_nl + 1;
                } else {
                    break;
                }
            }
            if did_renumber {
                replacement.push_str(&tail_renumbered);
            }
        }

        return Some(FormatEdit {
            replace_range: start..replace_end,
            replacement,
            new_selection: new_caret..new_caret,
        });
    }

    // 3. Bullet list (`- ` or `* `)
    if let Some(bullet_char) = trimmed
        .strip_prefix("- ")
        .map(|_| '-')
        .or_else(|| trimmed.strip_prefix("* ").map(|_| '*'))
    {
        let prefix_end = line_start + lead + 2;
        if start < prefix_end {
            return None;
        }
        let content_after = &line[lead + 2..];
        if start == end && content_after.trim().is_empty() {
            return Some(FormatEdit {
                replace_range: line_start..line_end,
                replacement: String::new(),
                new_selection: line_start..line_start,
            });
        }
        let insertion = format!("\n{indent}{bullet_char} ");
        let new_caret = start + insertion.len();
        return Some(FormatEdit {
            replace_range: start..end,
            replacement: insertion,
            new_selection: new_caret..new_caret,
        });
    }

    None
}

fn clamp_char_boundary(s: &str, mut idx: usize) -> usize {
    idx = idx.min(s.len());
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

fn is_single_star_delimiter(text: &str, pos: usize) -> bool {
    let bytes = text.as_bytes();
    if bytes.get(pos) != Some(&b'*') {
        return false;
    }
    let prev_star = pos > 0 && bytes.get(pos - 1) == Some(&b'*');
    let next_star = bytes.get(pos + 1) == Some(&b'*');
    !prev_star && !next_star
}

fn matches_marker_before(text: &str, pos: usize, marker: &str) -> bool {
    let m = marker.len();
    if pos < m || !text[..pos].ends_with(marker) {
        return false;
    }
    if marker == "*" {
        return is_single_star_delimiter(text, pos - 1);
    }
    true
}

fn matches_marker_after(text: &str, pos: usize, marker: &str) -> bool {
    if !text[pos..].starts_with(marker) {
        return false;
    }
    if marker == "*" {
        return is_single_star_delimiter(text, pos);
    }
    true
}

fn find_enclosing_inline_span(text: &str, caret: usize, marker: &str) -> Option<(usize, usize)> {
    let m = marker.len();
    let line_start = text[..caret].rfind('\n').map_or(0, |i| i + 1);
    let line_end = text[caret..].find('\n').map_or(text.len(), |i| caret + i);
    let line = &text[line_start..line_end];
    let rel_caret = caret - line_start;

    let mut i = 0usize;
    while i < line.len() {
        let is_open = if marker == "*" {
            is_single_star_delimiter(line, i)
        } else {
            line[i..].starts_with(marker)
        };
        if is_open {
            let content_start = i + m;
            let mut j = content_start;
            let mut found_close = None;
            while j + m <= line.len() {
                let is_close = if marker == "*" {
                    is_single_star_delimiter(line, j)
                } else {
                    line[j..].starts_with(marker)
                };
                if is_close {
                    found_close = Some(j);
                    break;
                }
                if let Some(ch) = line[j..].chars().next() {
                    j += ch.len_utf8();
                } else {
                    break;
                }
            }
            if let Some(close) = found_close {
                if rel_caret >= i && rel_caret <= close + m {
                    return Some((line_start + i, line_start + close + m));
                }
                i = close + m;
                continue;
            }
        }
        if let Some(ch) = line[i..].chars().next() {
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    None
}

fn compute_inline_toggle(text: &str, sel: Range<usize>, marker: &str) -> FormatEdit {
    let m = marker.len();
    let start = sel.start;
    let end = sel.end;

    if start < end {
        let selected = &text[start..end];
        // 1. Selected text itself includes matching outer markers (e.g. `**hello**`) -> unwrap
        if selected.len() >= 2 * m
            && selected.starts_with(marker)
            && selected.ends_with(marker)
            && (marker != "*" || (!selected.starts_with("**") && !selected.ends_with("**")))
        {
            let inner = selected[m..selected.len() - m].to_owned();
            let new_end = start + inner.len();
            return FormatEdit {
                replace_range: start..end,
                replacement: inner,
                new_selection: start..new_end,
            };
        }
        // 2. Markers sit immediately outside the selection -> unwrap
        if matches_marker_before(text, start, marker) && matches_marker_after(text, end, marker) {
            let inner = selected.to_owned();
            let new_start = start - m;
            let new_end = new_start + inner.len();
            return FormatEdit {
                replace_range: (start - m)..(end + m),
                replacement: inner,
                new_selection: new_start..new_end,
            };
        }
        // 3. Wrap selected text and keep the inner text selected so a second click toggles off
        let wrapped = format!("{marker}{selected}{marker}");
        return FormatEdit {
            replace_range: start..end,
            replacement: wrapped,
            new_selection: (start + m)..(end + m),
        };
    }

    // Empty selection (caret only):
    // 1. Right between empty paired markers (`**|**`) -> remove both markers
    if matches_marker_before(text, start, marker) && matches_marker_after(text, start, marker) {
        return FormatEdit {
            replace_range: (start - m)..(start + m),
            replacement: String::new(),
            new_selection: (start - m)..(start - m),
        };
    }

    // 2. Caret inside an existing formatted span on the same line -> unwrap it cleanly
    if let Some((span_start, span_end)) = find_enclosing_inline_span(text, start, marker) {
        let inner = text[span_start + m..span_end - m].to_owned();
        let new_caret = start.saturating_sub(span_start + m).min(inner.len()) + span_start;
        return FormatEdit {
            replace_range: span_start..span_end,
            replacement: inner,
            new_selection: new_caret..new_caret,
        };
    }

    // 3. Otherwise insert empty paired markers and center the caret between them (`**|**`)
    let paired = format!("{marker}{marker}");
    let caret = start + m;
    FormatEdit {
        replace_range: start..start,
        replacement: paired,
        new_selection: caret..caret,
    }
}

struct EnclosingFence {
    open_start: usize,
    body_start: usize,
    body_end: usize,
    close_end: usize,
}

fn find_enclosing_code_fence(text: &str, start: usize, end: usize) -> Option<EnclosingFence> {
    let mut pos = 0usize;
    let mut open: Option<(usize, usize)> = None;
    let bytes = text.as_bytes();
    while pos <= text.len() {
        let nl = text[pos..].find('\n').map_or(text.len(), |i| pos + i);
        let line = &text[pos..nl];
        let trimmed = line.trim_start_matches([' ', '\t']);
        if trimmed.starts_with("```") {
            if let Some((open_start, body_start)) = open.take() {
                let close_end = nl;
                let body_end = if pos > body_start && bytes.get(pos - 1) == Some(&b'\n') {
                    pos - 1
                } else {
                    pos.max(body_start)
                };
                if start >= open_start && end <= close_end {
                    return Some(EnclosingFence {
                        open_start,
                        body_start,
                        body_end,
                        close_end,
                    });
                }
            } else {
                let body_start = if nl < text.len() { nl + 1 } else { nl };
                open = Some((pos, body_start));
            }
        }
        if nl >= text.len() {
            break;
        }
        pos = nl + 1;
    }
    None
}

fn compute_code_toggle(text: &str, sel: Range<usize>) -> FormatEdit {
    let start = sel.start;
    let end = sel.end;

    // 1. Inside or spanning an existing fenced code block -> unwrap or remove if empty.
    if let Some(fence) = find_enclosing_code_fence(text, start, end) {
        let inner = if fence.body_end > fence.body_start {
            &text[fence.body_start..fence.body_end]
        } else {
            ""
        };
        if inner.is_empty() {
            return FormatEdit {
                replace_range: fence.open_start..fence.close_end,
                replacement: String::new(),
                new_selection: fence.open_start..fence.open_start,
            };
        }
        let owned = inner.to_owned();
        let mapped_start =
            start.saturating_sub(fence.body_start).min(owned.len()) + fence.open_start;
        let mapped_end = end.saturating_sub(fence.body_start).min(owned.len()) + fence.open_start;
        return FormatEdit {
            replace_range: fence.open_start..fence.close_end,
            replacement: owned,
            new_selection: mapped_start..mapped_end.max(mapped_start),
        };
    }

    // 2. Non-empty selection -> always wrap in a fenced code block (single-line or multi-line).
    if start < end {
        let selected = &text[start..end];
        let need_leading_nl = start > 0 && !text[..start].ends_with('\n');
        let need_trailing_nl = end < text.len() && !text[end..].starts_with('\n');
        let prefix = if need_leading_nl { "\n```\n" } else { "```\n" };
        let suffix = if need_trailing_nl { "\n```\n" } else { "\n```" };
        let wrapped = format!("{prefix}{selected}{suffix}");
        let new_start = start + prefix.len();
        let new_end = new_start + selected.len();
        return FormatEdit {
            replace_range: start..end,
            replacement: wrapped,
            new_selection: new_start..new_end,
        };
    }

    // 3. Collapsed caret on a blank line -> replace line with an empty fenced block.
    let line_start = text[..start].rfind('\n').map_or(0, |i| i + 1);
    let line_end = text[start..].find('\n').map_or(text.len(), |i| start + i);
    if text[line_start..line_end].trim().is_empty() {
        let block = "```\n\n```".to_owned();
        let caret = line_start + 4;
        return FormatEdit {
            replace_range: line_start..line_end,
            replacement: block,
            new_selection: caret..caret,
        };
    }

    // 4. Collapsed caret on a non-empty line -> insert a fenced block cleanly on its own lines.
    let need_leading_nl = start > 0 && !text[..start].ends_with('\n');
    let need_trailing_nl = start < text.len() && !text[start..].starts_with('\n');
    let prefix = if need_leading_nl { "\n```\n" } else { "```\n" };
    let suffix = if need_trailing_nl { "\n```\n" } else { "\n```" };
    let block = format!("{prefix}{suffix}");
    let caret = start + prefix.len();
    FormatEdit {
        replace_range: start..start,
        replacement: block,
        new_selection: caret..caret,
    }
}

fn strip_any_block_prefix(line: &str) -> &str {
    for prefix in [
        "### ", "## ", "# ", "- [ ] ", "- [x] ", "- [X] ", "* [ ] ", "* [x] ", "* [X] ", "- ",
        "* ", "> ",
    ] {
        if let Some(rest) = line.strip_prefix(prefix) {
            return rest;
        }
    }
    if let Some((_, plen)) = parse_ordered_prefix(line) {
        return &line[plen..];
    }
    line
}

fn split_indent(line: &str) -> (&str, &str) {
    let trimmed = line.trim_start_matches([' ', '\t']);
    let lead = line.len() - trimmed.len();
    (&line[..lead], trimmed)
}

fn map_selection(
    sel: &Range<usize>,
    first: usize,
    lines: &[&str],
    changed: &[String],
) -> Range<usize> {
    let project = |offset: usize| {
        let mut old = first;
        let mut new = first;
        for (before, after) in lines.iter().zip(changed) {
            if offset <= old + before.len() {
                let (indent, content) = split_indent(before);
                let body = strip_any_block_prefix(content);
                let left = before.len() - body.len();
                let right = after.len().saturating_sub(body.len());
                let column = offset - old;
                return new
                    + if column < indent.len() || (column == indent.len() && !sel.is_empty()) {
                        column
                    } else {
                        right + column.saturating_sub(left)
                    };
            }
            old += before.len() + 1;
            new += after.len() + 1;
        }
        new + offset.saturating_sub(old)
    };
    project(sel.start)..project(sel.end)
}

fn compute_numbered_list_toggle(text: &str, sel: Range<usize>) -> FormatEdit {
    let line_start = text[..sel.start].rfind('\n').map_or(0, |i| i + 1);
    let end_anchor = if sel.end > sel.start && text[..sel.end].ends_with('\n') {
        sel.end - 1
    } else {
        sel.end
    };
    let line_end = text[end_anchor..]
        .find('\n')
        .map_or(text.len(), |i| end_anchor + i);

    let slice = &text[line_start..line_end];
    let lines: Vec<&str> = slice.split('\n').collect();

    let non_empty_count = lines.iter().filter(|l| !l.trim().is_empty()).count();
    let all_ordered = if non_empty_count == 0 {
        lines
            .iter()
            .all(|l| parse_ordered_prefix(split_indent(l).1).is_some())
    } else {
        lines
            .iter()
            .filter(|l| !l.trim().is_empty())
            .all(|l| parse_ordered_prefix(split_indent(l).1).is_some())
    };

    // If continuing directly after a numbered line, pick `prev_num + 1`!
    let mut counter: u64 = if line_start > 0 {
        let prev_end = line_start - 1;
        let prev_start = text[..prev_end].rfind('\n').map_or(0, |i| i + 1);
        parse_ordered_prefix(split_indent(&text[prev_start..prev_end]).1)
            .map_or(1, |(n, _)| n.saturating_add(1))
    } else {
        1
    };

    let transformed: Vec<String> = lines
        .iter()
        .map(|line| {
            let (indent, trimmed) = split_indent(line);
            if all_ordered {
                parse_ordered_prefix(trimmed).map_or_else(
                    || (*line).to_owned(),
                    |(_, plen)| format!("{indent}{}", &trimmed[plen..]),
                )
            } else if non_empty_count > 0 && trimmed.is_empty() {
                (*line).to_owned()
            } else {
                let n = counter;
                counter = counter.saturating_add(1);
                format!("{indent}{n}. {}", strip_any_block_prefix(trimmed))
            }
        })
        .collect();

    let replacement = transformed.join("\n");
    let new_selection = map_selection(&sel, line_start, &lines, &transformed);

    FormatEdit {
        replace_range: line_start..line_end,
        replacement,
        new_selection,
    }
}

fn line_matches_prefix(line: &str, prefix: &str) -> bool {
    if prefix == "- " {
        return !is_checklist_prefix(line) && (line.starts_with("- ") || line.starts_with("* "));
    }
    if prefix == "- [ ] " {
        line.starts_with("- [ ] ")
            || line.starts_with("- [x] ")
            || line.starts_with("- [X] ")
            || line.starts_with("* [ ] ")
            || line.starts_with("* [x] ")
            || line.starts_with("* [X] ")
    } else {
        line.starts_with(prefix)
    }
}

fn strip_matching_prefix<'a>(line: &'a str, prefix: &str) -> &'a str {
    if prefix == "- " {
        return line
            .strip_prefix("* ")
            .or_else(|| line.strip_prefix("- "))
            .unwrap_or(line);
    }
    if prefix == "- [ ] " {
        for p in ["- [ ] ", "- [x] ", "- [X] ", "* [ ] ", "* [x] ", "* [X] "] {
            if let Some(rest) = line.strip_prefix(p) {
                return rest;
            }
        }
        line
    } else {
        line.strip_prefix(prefix).unwrap_or(line)
    }
}

fn compute_block_toggle(text: &str, sel: Range<usize>, prefix: &str) -> FormatEdit {
    let line_start = text[..sel.start].rfind('\n').map_or(0, |i| i + 1);
    let end_anchor = if sel.end > sel.start && text[..sel.end].ends_with('\n') {
        sel.end - 1
    } else {
        sel.end
    };
    let line_end = text[end_anchor..]
        .find('\n')
        .map_or(text.len(), |i| end_anchor + i);

    let slice = &text[line_start..line_end];
    let lines: Vec<&str> = slice.split('\n').collect();

    let non_empty_count = lines.iter().filter(|l| !l.trim().is_empty()).count();
    let all_have_prefix = if non_empty_count == 0 {
        lines
            .iter()
            .all(|l| line_matches_prefix(split_indent(l).1, prefix))
    } else {
        lines
            .iter()
            .filter(|l| !l.trim().is_empty())
            .all(|l| line_matches_prefix(split_indent(l).1, prefix))
    };

    let transformed: Vec<String> = lines
        .iter()
        .map(|line| {
            let (indent, trimmed) = split_indent(line);
            if all_have_prefix {
                format!("{indent}{}", strip_matching_prefix(trimmed, prefix))
            } else if (non_empty_count > 0 && trimmed.is_empty())
                || line_matches_prefix(trimmed, prefix)
            {
                (*line).to_owned()
            } else {
                format!("{indent}{prefix}{}", strip_any_block_prefix(trimmed))
            }
        })
        .collect();

    let replacement = transformed.join("\n");
    let new_selection = map_selection(&sel, line_start, &lines, &transformed);

    FormatEdit {
        replace_range: line_start..line_end,
        replacement,
        new_selection,
    }
}

/// Inline styled span inside paragraphs and bullet items.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InlineSpan {
    Plain(String),
    Bold(String),
    Italic(String),
    Strike(String),
    Code(String),
}

/// Syntax token kind inside fenced code blocks (mapped 1:1 to Orbit `--d-code*` tokens).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodeTokenKind {
    Plain,
    Key,
    Value,
    Command,
    Identifier,
}

/// Parsed Markdown block for Live interactive & Preview rendering.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MdBlock {
    Blank,
    Heading {
        level: u8,
        text: String,
    },
    Paragraph {
        spans: Vec<InlineSpan>,
    },
    Bullet {
        spans: Vec<InlineSpan>,
    },
    OrderedItem {
        number: String,
        spans: Vec<InlineSpan>,
    },
    Checklist {
        /// 0-based checklist item index matching `aeronote_domain::toggle_checklist_item`.
        index: usize,
        checked: bool,
        text: String,
    },
    Blockquote {
        text: String,
    },
    Image {
        alt: String,
        path: String,
    },
    CodeBlock {
        lang: String,
        code: String,
    },
}

/// Computes `(word_count, reading_minutes)` for Markdown text statistics.
#[cfg(test)]
#[must_use]
pub fn reading_stats(body: &str) -> (usize, usize) {
    let words = body.split_whitespace().count();
    let mins = if words == 0 { 0 } else { words.div_ceil(200) };
    (words, mins)
}

/// Parses Markdown note body into structured Orbit display blocks while keeping checklist
/// indices 100% consistent with `aeronote_domain::extract_checklist`.
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn parse_markdown_blocks(body: &str) -> Vec<MdBlock> {
    let mut blocks = Vec::new();
    let mut in_fence = false;
    let mut fence_lang = String::new();
    let mut fence_lines: Vec<&str> = Vec::new();
    let mut checklist_idx = 0usize;

    for raw_line in body.lines() {
        let trimmed = raw_line.trim_start();
        if let Some(rest) = trimmed.strip_prefix("```") {
            if in_fence {
                blocks.push(MdBlock::CodeBlock {
                    lang: if fence_lang.is_empty() {
                        "text".to_owned()
                    } else {
                        fence_lang.clone()
                    },
                    code: fence_lines.join("\n"),
                });
                in_fence = false;
                fence_lang.clear();
                fence_lines.clear();
            } else {
                in_fence = true;
                fence_lang.clear();
                fence_lang.push_str(rest.trim());
                fence_lines.clear();
            }
            continue;
        }
        if in_fence {
            fence_lines.push(raw_line);
            continue;
        }

        if trimmed.is_empty() {
            blocks.push(MdBlock::Blank);
            continue;
        }

        if let Some(text) = trimmed.strip_prefix("### ") {
            blocks.push(MdBlock::Heading {
                level: 3,
                text: text.trim().to_owned(),
            });
            continue;
        }
        if let Some(text) = trimmed.strip_prefix("## ") {
            blocks.push(MdBlock::Heading {
                level: 2,
                text: text.trim().to_owned(),
            });
            continue;
        }
        if let Some(text) = trimmed.strip_prefix("# ") {
            blocks.push(MdBlock::Heading {
                level: 1,
                text: text.trim().to_owned(),
            });
            continue;
        }
        if let Some((alt, path)) = aeronote_domain::parse_markdown_image_line(trimmed) {
            blocks.push(MdBlock::Image { alt, path });
            continue;
        }
        if let Some(text) = trimmed.strip_prefix("> ") {
            blocks.push(MdBlock::Blockquote {
                text: text.trim().to_owned(),
            });
            continue;
        }
        if let Some(rest) = trimmed
            .strip_prefix("- [")
            .or_else(|| trimmed.strip_prefix("* ["))
            && let Some(after_box) = rest.get(1..).and_then(|s| s.strip_prefix(']'))
        {
            let marker = rest.as_bytes()[0];
            if matches!(marker, b' ' | b'x' | b'X')
                && (after_box.is_empty() || after_box.starts_with(' '))
            {
                let label = after_box.strip_prefix(' ').unwrap_or(after_box).to_owned();
                blocks.push(MdBlock::Checklist {
                    index: checklist_idx,
                    checked: marker != b' ',
                    text: label,
                });
                checklist_idx += 1;
                continue;
            }
        }
        if let Some(rest) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
        {
            blocks.push(MdBlock::Bullet {
                spans: parse_inline_spans(rest),
            });
            continue;
        }
        if let Some((num, plen)) = parse_ordered_prefix(trimmed) {
            blocks.push(MdBlock::OrderedItem {
                number: num.to_string(),
                spans: parse_inline_spans(&trimmed[plen..]),
            });
            continue;
        }

        blocks.push(MdBlock::Paragraph {
            spans: parse_inline_spans(raw_line),
        });
    }

    if in_fence {
        blocks.push(MdBlock::CodeBlock {
            lang: if fence_lang.is_empty() {
                "text".to_owned()
            } else {
                fence_lang
            },
            code: fence_lines.join("\n"),
        });
    }

    blocks
}

/// Parses inline `**bold**`, `*italic*`, `~~strike~~`, and `` `code` `` spans cleanly.
#[must_use]
pub fn parse_inline_spans(line: &str) -> Vec<InlineSpan> {
    let mut spans = Vec::new();
    let bytes = line.as_bytes();
    let mut i = 0usize;
    let mut plain_start = 0usize;

    let flush_plain = |spans: &mut Vec<InlineSpan>, start: usize, end: usize| {
        if end > start {
            spans.push(InlineSpan::Plain(line[start..end].to_owned()));
        }
    };

    while i < bytes.len() {
        if line[i..].starts_with("**")
            && let Some(rel_end) = line[i + 2..].find("**")
            && rel_end > 0
        {
            flush_plain(&mut spans, plain_start, i);
            spans.push(InlineSpan::Bold(line[i + 2..i + 2 + rel_end].to_owned()));
            i += rel_end + 4;
            plain_start = i;
            continue;
        }
        if line[i..].starts_with("~~")
            && let Some(rel_end) = line[i + 2..].find("~~")
            && rel_end > 0
        {
            flush_plain(&mut spans, plain_start, i);
            spans.push(InlineSpan::Strike(line[i + 2..i + 2 + rel_end].to_owned()));
            i += rel_end + 4;
            plain_start = i;
            continue;
        }
        if bytes[i] == b'`'
            && let Some(rel_end) = line[i + 1..].find('`')
            && rel_end > 0
        {
            flush_plain(&mut spans, plain_start, i);
            spans.push(InlineSpan::Code(line[i + 1..i + 1 + rel_end].to_owned()));
            i += rel_end + 2;
            plain_start = i;
            continue;
        }
        if bytes[i] == b'*'
            && is_single_star_delimiter(line, i)
            && !line[i + 1..].starts_with(' ')
            && let Some(rel_end) = find_closing_single_star(line, i + 1)
            && rel_end > 0
        {
            flush_plain(&mut spans, plain_start, i);
            spans.push(InlineSpan::Italic(line[i + 1..i + 1 + rel_end].to_owned()));
            i += rel_end + 2;
            plain_start = i;
            continue;
        }
        // Advance one UTF-8 character safely
        if let Some(ch) = line[i..].chars().next() {
            i += ch.len_utf8();
        } else {
            break;
        }
    }

    flush_plain(&mut spans, plain_start, bytes.len());
    if spans.is_empty() {
        spans.push(InlineSpan::Plain(String::new()));
    }
    spans
}

/// Tokenizes one line of a fenced code block into Orbit semantic syntax spans
/// (`Key`, `Value`, `Command`, `Identifier`, `Plain`).
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn tokenize_code_line(line: &str) -> Vec<(CodeTokenKind, String)> {
    let mut out = Vec::new();
    let trimmed = line.trim_start();
    if trimmed.starts_with('#') || trimmed.starts_with("//") {
        out.push((CodeTokenKind::Identifier, line.to_owned()));
        return out;
    }

    // Key-value config/JSON/YAML/Hyprland line (`key = value` or `"key": value`),
    // avoiding URLs (`https://...`) and timestamps (`08:30`).
    if let Some((lhs, rhs)) = line.split_once(':')
        && !lhs.contains(' ')
        && !lhs.is_empty()
        && !rhs.starts_with("//")
        && !lhs.trim().chars().all(|c| c.is_ascii_digit())
    {
        out.push((CodeTokenKind::Key, lhs.to_owned()));
        out.push((CodeTokenKind::Plain, ":".to_owned()));
        out.push((CodeTokenKind::Value, rhs.to_owned()));
        return out;
    }
    if let Some((lhs, rhs)) = line.split_once('=')
        && !lhs.trim().contains(' ')
        && !lhs.trim().is_empty()
    {
        out.push((CodeTokenKind::Key, lhs.to_owned()));
        out.push((CodeTokenKind::Plain, "=".to_owned()));
        out.push((CodeTokenKind::Value, rhs.to_owned()));
        return out;
    }

    // Keyword/command highlighting per token
    let mut cur_start = 0usize;
    let bytes = line.as_bytes();
    while cur_start < bytes.len() {
        if bytes[cur_start] == b'"' || bytes[cur_start] == b'\'' {
            let q = bytes[cur_start];
            let mut end = cur_start + 1;
            while end < bytes.len() {
                if bytes[end] == q {
                    end += 1;
                    break;
                }
                end += 1;
            }
            out.push((CodeTokenKind::Value, line[cur_start..end].to_owned()));
            cur_start = end;
            continue;
        }
        if bytes[cur_start].is_ascii_alphanumeric()
            || bytes[cur_start] == b'_'
            || bytes[cur_start] == b'-'
        {
            let mut end = cur_start;
            while end < bytes.len()
                && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_' || bytes[end] == b'-')
            {
                end += 1;
            }
            let word = &line[cur_start..end];
            let kind = if matches!(
                word,
                "fn" | "let"
                    | "mut"
                    | "pub"
                    | "struct"
                    | "enum"
                    | "impl"
                    | "use"
                    | "async"
                    | "await"
                    | "if"
                    | "else"
                    | "match"
                    | "return"
                    | "const"
                    | "def"
                    | "class"
                    | "import"
                    | "from"
                    | "bind"
                    | "exec"
                    | "windowrulev2"
                    | "layerrule"
            ) {
                CodeTokenKind::Key
            } else if matches!(
                word,
                "aeronote" | "cargo" | "git" | "hyprctl" | "sudo" | "pacman" | "curl" | "ssh"
            ) {
                CodeTokenKind::Command
            } else if word.starts_with("--") || word.chars().all(|c| c.is_ascii_digit() || c == ':')
            {
                CodeTokenKind::Value
            } else if word.chars().next().is_some_and(char::is_uppercase) {
                CodeTokenKind::Identifier
            } else {
                CodeTokenKind::Plain
            };
            out.push((kind, word.to_owned()));
            cur_start = end;
            continue;
        }
        if let Some(ch) = line[cur_start..].chars().next() {
            let end = cur_start + ch.len_utf8();
            out.push((CodeTokenKind::Plain, line[cur_start..end].to_owned()));
            cur_start = end;
        } else {
            break;
        }
    }
    out
}

/// Real-time Orbit Markdown syntax highlighter plugged directly into `gpui-component`'s `Editor`
/// for the Raw Markdown editing mode (`--d-code*` & Orbit accent heading/marker styles).
#[derive(Debug)]
pub struct OrbitMarkdownHighlighter {
    dark: bool,
    runs: Vec<(Range<usize>, HighlightStyle)>,
}

impl OrbitMarkdownHighlighter {
    /// Creates a new Orbit Markdown syntax highlighter for the active Light or Dark theme.
    #[must_use]
    pub const fn new(dark: bool) -> Self {
        Self {
            dark,
            runs: Vec::new(),
        }
    }

    #[allow(clippy::too_many_lines)]
    fn recompute(&mut self, text: &str) {
        let theme = OrbitTheme::resolve(self.dark);
        let heading_style = HighlightStyle {
            color: Some(theme.accent),
            font_weight: Some(FontWeight::BOLD),
            ..HighlightStyle::default()
        };
        let marker_style = HighlightStyle {
            color: Some(theme.accent),
            font_weight: Some(FontWeight::SEMIBOLD),
            ..HighlightStyle::default()
        };
        let bold_style = HighlightStyle {
            font_weight: Some(FontWeight::BOLD),
            ..HighlightStyle::default()
        };
        let italic_style = HighlightStyle {
            font_style: Some(FontStyle::Italic),
            ..HighlightStyle::default()
        };
        let strike_style = HighlightStyle {
            color: Some(theme.muted),
            strikethrough: Some(StrikethroughStyle {
                thickness: gpui::px(1.0),
                color: Some(theme.muted),
            }),
            ..HighlightStyle::default()
        };
        let code_style = HighlightStyle {
            color: Some(theme.code_command),
            ..HighlightStyle::default()
        };
        let quote_style = HighlightStyle {
            color: Some(theme.muted),
            font_style: Some(FontStyle::Italic),
            ..HighlightStyle::default()
        };
        let fence_style = HighlightStyle {
            color: Some(theme.code_key),
            ..HighlightStyle::default()
        };

        self.runs.clear();
        let mut offset = 0usize;
        let mut in_fence = false;

        for line in text.split_inclusive('\n') {
            let line_len = line.len();
            let content = line.strip_suffix('\n').unwrap_or(line);
            let trimmed = content.trim_start();
            let lead = content.len() - trimmed.len();

            if trimmed.starts_with("```") {
                in_fence = !in_fence;
                self.runs.push((offset..offset + line_len, fence_style));
            } else if in_fence {
                self.runs.push((offset..offset + line_len, code_style));
            } else if is_markdown_heading_line(trimmed) {
                self.runs.push((offset..offset + line_len, heading_style));
            } else if trimmed.starts_with("> ") {
                self.runs
                    .push((offset + lead..offset + lead + 2, marker_style));
                self.runs
                    .push((offset + lead + 2..offset + line_len, quote_style));
            } else if is_checklist_prefix(trimmed) {
                let marker_len = 5.min(trimmed.len());
                self.runs
                    .push((offset + lead..offset + lead + marker_len, marker_style));
                highlight_inline_runs(
                    content,
                    offset,
                    (lead + marker_len).min(content.len()),
                    bold_style,
                    italic_style,
                    strike_style,
                    code_style,
                    marker_style,
                    &mut self.runs,
                );
            } else if trimmed.starts_with("- ") || trimmed.starts_with("* ") {
                self.runs
                    .push((offset + lead..offset + lead + 2, marker_style));
                highlight_inline_runs(
                    content,
                    offset,
                    lead + 2,
                    bold_style,
                    italic_style,
                    strike_style,
                    code_style,
                    marker_style,
                    &mut self.runs,
                );
            } else if let Some((_, plen)) = parse_ordered_prefix(trimmed) {
                self.runs
                    .push((offset + lead..offset + lead + plen, marker_style));
                highlight_inline_runs(
                    content,
                    offset,
                    (lead + plen).min(content.len()),
                    bold_style,
                    italic_style,
                    strike_style,
                    code_style,
                    marker_style,
                    &mut self.runs,
                );
            } else {
                highlight_inline_runs(
                    content,
                    offset,
                    0,
                    bold_style,
                    italic_style,
                    strike_style,
                    code_style,
                    marker_style,
                    &mut self.runs,
                );
            }
            offset += line_len;
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn highlight_inline_runs(
    content: &str,
    line_offset: usize,
    start_in_line: usize,
    bold_style: HighlightStyle,
    italic_style: HighlightStyle,
    strike_style: HighlightStyle,
    code_style: HighlightStyle,
    marker_style: HighlightStyle,
    out: &mut Vec<(Range<usize>, HighlightStyle)>,
) {
    let bytes = content.as_bytes();
    let mut i = start_in_line;
    while i < bytes.len() {
        if content[i..].starts_with("**")
            && let Some(end_rel) = content[i + 2..].find("**")
        {
            out.push((line_offset + i..line_offset + i + 2, marker_style));
            if end_rel > 0 {
                out.push((
                    line_offset + i + 2..line_offset + i + 2 + end_rel,
                    bold_style,
                ));
            }
            out.push((
                line_offset + i + 2 + end_rel..line_offset + i + 4 + end_rel,
                marker_style,
            ));
            i += end_rel + 4;
            continue;
        }
        if content[i..].starts_with("~~")
            && let Some(end_rel) = content[i + 2..].find("~~")
        {
            out.push((line_offset + i..line_offset + i + 2, marker_style));
            if end_rel > 0 {
                out.push((
                    line_offset + i + 2..line_offset + i + 2 + end_rel,
                    strike_style,
                ));
            }
            out.push((
                line_offset + i + 2 + end_rel..line_offset + i + 4 + end_rel,
                marker_style,
            ));
            i += end_rel + 4;
            continue;
        }
        if bytes[i] == b'`'
            && let Some(end_rel) = content[i + 1..].find('`')
        {
            out.push((line_offset + i..line_offset + i + end_rel + 2, code_style));
            i += end_rel + 2;
            continue;
        }
        if bytes[i] == b'*'
            && is_single_star_delimiter(content, i)
            && !content[i + 1..].starts_with(' ')
            && let Some(end_rel) = find_closing_single_star(content, i + 1)
        {
            out.push((line_offset + i..line_offset + i + 1, marker_style));
            if end_rel > 0 {
                out.push((
                    line_offset + i + 1..line_offset + i + 1 + end_rel,
                    italic_style,
                ));
            }
            out.push((
                line_offset + i + 1 + end_rel..line_offset + i + 2 + end_rel,
                marker_style,
            ));
            i += end_rel + 2;
            continue;
        }
        if let Some(ch) = content[i..].chars().next() {
            i += ch.len_utf8();
        } else {
            break;
        }
    }
}

fn find_closing_single_star(text: &str, search_start: usize) -> Option<usize> {
    let mut pos = search_start;
    while pos < text.len() {
        if is_single_star_delimiter(text, pos) && !text[..pos].ends_with(' ') {
            return Some(pos - search_start);
        }
        if let Some(ch) = text[pos..].chars().next() {
            pos += ch.len_utf8();
        } else {
            break;
        }
    }
    None
}

fn is_markdown_heading_line(trimmed: &str) -> bool {
    let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
    (1..=6).contains(&hashes) && trimmed.as_bytes().get(hashes) == Some(&b' ')
}

fn is_checklist_prefix(trimmed: &str) -> bool {
    let Some(rest) = trimmed
        .strip_prefix("- [")
        .or_else(|| trimmed.strip_prefix("* ["))
    else {
        return false;
    };
    let Some(after_box) = rest.get(1..).and_then(|s| s.strip_prefix(']')) else {
        return false;
    };
    matches!(rest.as_bytes()[0], b' ' | b'x' | b'X')
        && (after_box.is_empty() || after_box.starts_with(' '))
}

impl InputHighlighter for OrbitMarkdownHighlighter {
    fn language(&self) -> SharedString {
        SharedString::from("markdown")
    }

    fn update(
        &mut self,
        _edit: Option<InputEdit>,
        text: &Rope,
        _folding: bool,
        _window: &mut Window,
        _cx: &mut Context<EditorState>,
    ) {
        self.recompute(&text.to_string());
    }

    fn styles(
        &self,
        range: &Range<usize>,
        _resolver: &dyn HighlightStyleResolver,
    ) -> Vec<(Range<usize>, HighlightStyle)> {
        let mut result = Vec::new();
        let mut cursor = range.start;
        for (run, style) in &self.runs {
            if run.end <= range.start {
                continue;
            }
            if run.start >= range.end {
                break;
            }
            let s = run.start.max(range.start);
            let e = run.end.min(range.end);
            if s > cursor {
                result.push((cursor..s, HighlightStyle::default()));
            }
            if e > s {
                result.push((s..e, *style));
                cursor = e;
            }
        }
        if cursor < range.end {
            result.push((cursor..range.end, HighlightStyle::default()));
        }
        result
    }

    fn fold_ranges(&self, _text: &Rope) -> Vec<FoldRange> {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_headings_checklists_quotes_and_fenced_code() {
        let md = "\
# Japan in spring

Two weeks with **Tokyo** and `Kyoto`.

- [x] Book flight
- [ ] Reserve ryokan

> Leave one afternoon unplanned.

```bash
aeronote toggle --expanded
```
";
        let blocks = parse_markdown_blocks(md);
        assert_eq!(blocks[1], MdBlock::Blank);
        assert_eq!(
            parse_markdown_blocks("a\n\n\nb\n")
                .iter()
                .filter(|b| matches!(b, MdBlock::Blank))
                .count(),
            2
        );
        assert!(
            matches!(&blocks[0], MdBlock::Heading { level: 1, text } if text == "Japan in spring")
        );
        assert!(matches!(
            &blocks[4],
            MdBlock::Checklist {
                index: 0,
                checked: true,
                text
            } if text == "Book flight"
        ));
        assert!(matches!(
            &blocks[5],
            MdBlock::Checklist {
                index: 1,
                checked: false,
                text
            } if text == "Reserve ryokan"
        ));
        assert!(matches!(&blocks[7], MdBlock::Blockquote { text } if text.contains("unplanned")));
        assert!(matches!(
            &blocks[9],
            MdBlock::CodeBlock { lang, code } if lang == "bash" && code.contains("aeronote toggle")
        ));

        let img_blocks = parse_markdown_blocks("![diagram](attachments/abc.png)\nAfter");
        assert_eq!(
            img_blocks[0],
            MdBlock::Image {
                alt: "diagram".to_owned(),
                path: "attachments/abc.png".to_owned(),
            }
        );
    }

    #[test]
    fn computes_reading_stats_accurately() {
        assert_eq!(reading_stats(""), (0, 0));
        assert_eq!(reading_stats("hello world"), (2, 1));
        let long = "word ".repeat(401);
        assert_eq!(reading_stats(&long), (401, 3));
    }

    fn apply_edit(text: &str, edit: &FormatEdit) -> String {
        let mut out = String::with_capacity(text.len() + edit.replacement.len());
        out.push_str(&text[..edit.replace_range.start]);
        out.push_str(&edit.replacement);
        out.push_str(&text[edit.replace_range.end..]);
        out
    }

    #[test]
    fn inline_bold_toggles_cleanly_without_placeholder_spam() {
        // Clicking Bold at end of word inserts empty markers with centered caret (never "**bold**")
        let e1 = compute_markdown_format("hello ", 6..6, FormatAction::Bold);
        let t1 = apply_edit("hello ", &e1);
        assert_eq!(t1, "hello ****");
        assert_eq!(e1.new_selection, 8..8);

        // Clicking Bold a second time toggles off back to original text
        let e2 = compute_markdown_format(&t1, e1.new_selection, FormatAction::Bold);
        let t2 = apply_edit(&t1, &e2);
        assert_eq!(t2, "hello ");
        assert_eq!(e2.new_selection, 6..6);

        // Wrapping selected word keeps inner word selected, second click unwraps cleanly
        let e3 = compute_markdown_format("hello world", 6..11, FormatAction::Bold);
        let t3 = apply_edit("hello world", &e3);
        assert_eq!(t3, "hello **world**");
        assert_eq!(e3.new_selection, 8..13);

        let e4 = compute_markdown_format(&t3, e3.new_selection, FormatAction::Bold);
        let t4 = apply_edit(&t3, &e4);
        assert_eq!(t4, "hello world");
        assert_eq!(e4.new_selection, 6..11);

        // Caret inside existing bold span unwraps it
        let e5 = compute_markdown_format("hello **world**", 10..10, FormatAction::Bold);
        assert_eq!(apply_edit("hello **world**", &e5), "hello world");
        assert_eq!(e5.new_selection, 8..8);
    }

    #[test]
    fn block_and_code_formatting_toggle_and_swap_prefixes() {
        // Heading toggles on empty line without fake "Heading" text
        let h2 = compute_markdown_format("", 0..0, FormatAction::H2);
        assert_eq!(apply_edit("", &h2), "## ");
        assert_eq!(h2.new_selection, 3..3);

        // Swapping H2 -> H1 replaces prefix instead of stacking "# ## "
        let h1 = compute_markdown_format("## Title", 8..8, FormatAction::H1);
        assert_eq!(apply_edit("## Title", &h1), "# Title");
        assert_eq!(h1.new_selection, 7..7);

        // Clicking H1 again strips heading cleanly
        let plain = compute_markdown_format("# Title", 7..7, FormatAction::H1);
        assert_eq!(apply_edit("# Title", &plain), "Title");
        assert_eq!(plain.new_selection, 5..5);

        // Code block always inserts/toggles fenced ``` blocks (never single backticks)
        let after_text = compute_markdown_format("run ", 4..4, FormatAction::CodeBlock);
        assert_eq!(apply_edit("run ", &after_text), "run \n```\n\n```");
        assert_eq!(after_text.new_selection, 9..9);

        let fenced = compute_markdown_format("", 0..0, FormatAction::CodeBlock);
        assert_eq!(apply_edit("", &fenced), "```\n\n```");
        assert_eq!(fenced.new_selection, 4..4);

        // Toggling empty fenced block removes it cleanly
        let removed = compute_markdown_format("```\n\n```", 4..4, FormatAction::CodeBlock);
        assert_eq!(apply_edit("```\n\n```", &removed), "");
        assert_eq!(removed.new_selection, 0..0);

        // Single-line selection wraps into fenced block and toggles cleanly back
        let wrapped = compute_markdown_format("cargo test", 0..10, FormatAction::CodeBlock);
        let wrapped_text = apply_edit("cargo test", &wrapped);
        assert_eq!(wrapped_text, "```\ncargo test\n```");
        assert_eq!(wrapped.new_selection, 4..14);

        let unwrapped = compute_markdown_format(
            &wrapped_text,
            wrapped.new_selection.clone(),
            FormatAction::CodeBlock,
        );
        assert_eq!(apply_edit(&wrapped_text, &unwrapped), "cargo test");
        assert_eq!(unwrapped.new_selection, 0..10);

        // Active format detection highlights CodeBlock for fenced blocks, not inline backticks
        assert!(detect_active_formats(&wrapped_text, 6..6).code);
        assert!(!detect_active_formats("use `cargo` now", 7..7).code);
    }

    #[test]
    fn list_conversions_keep_partial_unicode_selections() {
        for prefix in ["", "- ", "12. ", "- [x] "] {
            let text = format!("{prefix}one αβ🙂 three");
            let start = prefix.len() + "one ".len();
            let selection = start..start + "αβ🙂".len();
            for action in [
                FormatAction::NumberedList,
                FormatAction::Bullet,
                FormatAction::Checklist,
            ] {
                let edit = compute_markdown_format(&text, selection.clone(), action);
                let result = apply_edit(&text, &edit);
                assert_eq!(&result[edit.new_selection], "αβ🙂");
            }
        }
    }

    #[test]
    fn numbered_list_toggle_preview_and_enter_continuation() {
        // Toggle numbered list on multi-line selection
        let e1 = compute_markdown_format("Milk\nEggs\nBread", 0..15, FormatAction::NumberedList);
        let t1 = apply_edit("Milk\nEggs\nBread", &e1);
        assert_eq!(t1, "1. Milk\n2. Eggs\n3. Bread");

        // Preview parses OrderedItem blocks accurately
        let blocks = parse_markdown_blocks(&t1);
        assert_eq!(blocks.len(), 3);
        assert!(matches!(&blocks[0], MdBlock::OrderedItem { number, .. } if number == "1"));
        assert!(matches!(&blocks[2], MdBlock::OrderedItem { number, .. } if number == "3"));

        // Toggling again strips numbers cleanly
        let e2 = compute_markdown_format(&t1, 0..t1.len(), FormatAction::NumberedList);
        assert_eq!(apply_edit(&t1, &e2), "Milk\nEggs\nBread");

        // Pressing Enter at end of item 3 continues with 4.
        let enter_end = compute_list_enter_edit(&t1, t1.len()..t1.len()).expect("continue 4.");
        let t2 = apply_edit(&t1, &enter_end);
        assert_eq!(t2, "1. Milk\n2. Eggs\n3. Bread\n4. ");
        assert_eq!(enter_end.new_selection, t2.len()..t2.len());

        // Pressing Enter on empty "4. " exits the list cleanly!
        let exit = compute_list_enter_edit(&t2, t2.len()..t2.len()).expect("exit list");
        let t3 = apply_edit(&t2, &exit);
        assert_eq!(t3, "1. Milk\n2. Eggs\n3. Bread\n");
        assert_eq!(exit.new_selection, t3.len()..t3.len());

        // Pressing Enter mid-list (after "1. Milk") inserts "2. " AND renumbers 2->3, 3->4!
        let mid_pos = "1. Milk".len();
        let mid = compute_list_enter_edit(&t1, mid_pos..mid_pos).expect("mid enter");
        let t_mid = apply_edit(&t1, &mid);
        assert_eq!(t_mid, "1. Milk\n2. \n3. Eggs\n4. Bread");
        assert_eq!(
            mid.new_selection,
            "1. Milk\n2. ".len().."1. Milk\n2. ".len()
        );

        // Bullet & checklist Enter continuation + empty exit
        let b_cont = compute_list_enter_edit("- [x] Done", 10..10).expect("checklist cont");
        assert_eq!(apply_edit("- [x] Done", &b_cont), "- [x] Done\n- [ ] ");
        let b_exit = compute_list_enter_edit("- [ ] ", 6..6).expect("checklist exit");
        assert_eq!(apply_edit("- [ ] ", &b_exit), "");

        // Dynamic active format detection reflects cursor context accurately
        let f_h1 = detect_active_formats("# Hello **bold**", 11..11);
        assert!(f_h1.h1 && !f_h1.h2 && f_h1.bold && f_h1.any_text_style());
        let f_plain = detect_active_formats("Plain text", 4..4);
        assert!(!f_plain.h1 && !f_plain.h2 && !f_plain.any_text_style());
        let f_num = detect_active_formats("2. *ital*", 5..5);
        assert!(f_num.numbered && f_num.italic && !f_num.bullet);
    }
}
