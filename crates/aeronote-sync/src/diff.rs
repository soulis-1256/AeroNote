use aeronote_domain::{Note, NoteId, slugify_title};
use chrono::{DateTime, Utc};
use diffy::{DiffOptions, Line};

/// One device's version of a conflicting region inside an N-way inline conflict view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlineConflictVariant {
    /// Stable device slot index (`0` = primary note, `1..=N` = conflict copy order) for flat tonal colors.
    pub device_index: u32,
    /// Friendly device label (e.g. `"This device"`, `"Pixel 9"`).
    pub device_label: String,
    /// Non-empty Markdown lines contributed by this device in this region.
    pub lines: Vec<String>,
    /// Whether this variant starts selected when opening Resolve Conflict.
    pub default_selected: bool,
}

/// Ordered segment rendered inside the inline conflict resolver.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InlineConflictSegment {
    /// Unchanged Markdown identical across all devices.
    Unchanged {
        /// Joined Markdown lines for this unchanged stretch.
        markdown: String,
    },
    /// Conflicting region where one or more devices differ.
    Conflict {
        /// Zero-based conflict group index.
        group_index: u32,
        /// Non-empty device variants for this region.
        variants: Vec<InlineConflictVariant>,
    },
}

/// Complete N-way inline conflict view for one note and all of its unresolved conflict copies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlineConflictView {
    /// Primary note being resolved.
    pub note_id: NoteId,
    /// Digest of the primary and exactly the versions reviewed, in display order.
    pub revision: String,
    /// All conflict copy note IDs folded into this view.
    pub conflict_note_ids: Vec<NoteId>,
    /// Ordered unchanged + conflict segments making up the full note once.
    pub segments: Vec<InlineConflictSegment>,
}

impl InlineConflictView {
    /// Returns default per-group checkbox selections matching each variant's `default_selected`.
    #[must_use]
    pub fn default_selections(&self) -> Vec<Vec<bool>> {
        self.segments
            .iter()
            .filter_map(|seg| match seg {
                InlineConflictSegment::Unchanged { .. } => None,
                InlineConflictSegment::Conflict { variants, .. } => {
                    Some(variants.iter().map(|v| v.default_selected).collect())
                }
            })
            .collect()
    }

    /// Assembles the resolved Markdown body from per-group checkbox selections.
    #[must_use]
    pub fn assemble(&self, selections: &[Vec<bool>]) -> String {
        let mut out: Vec<&str> = Vec::new();
        for seg in &self.segments {
            match seg {
                InlineConflictSegment::Unchanged { markdown } => {
                    out.extend(markdown.split('\n'));
                }
                InlineConflictSegment::Conflict {
                    group_index,
                    variants,
                } => {
                    let chosen = selections.get(*group_index as usize);
                    for (idx, variant) in variants.iter().enumerate() {
                        let is_selected = chosen
                            .and_then(|g| g.get(idx).copied())
                            .unwrap_or(variant.default_selected);
                        if is_selected {
                            out.extend(variant.lines.iter().map(String::as_str));
                        }
                    }
                }
            }
        }
        out.join("\n")
    }
}

#[derive(Debug, Clone)]
struct CopyHunk {
    start: usize,
    end: usize,
    replacement: Vec<String>,
}

/// Builds an N-way inline conflict view combining `primary` with 1..N conflict copies so the UI
/// renders the full note once with stacked device-colored variant cards only where devices differ.
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn build_inline_conflict_view(
    primary: &Note,
    primary_label: &str,
    copies: &[(&Note, String)],
) -> InlineConflictView {
    let primary_norm = normalize_body_for_diff(&primary.body);
    let primary_lines: Vec<String> = if primary_norm.is_empty() {
        Vec::new()
    } else {
        primary_norm.lines().map(ToOwned::to_owned).collect()
    };

    let mut per_copy_hunks: Vec<Vec<CopyHunk>> = Vec::with_capacity(copies.len());
    let mut all_intervals: Vec<(usize, usize)> = Vec::new();

    for (copy_note, _) in copies {
        let copy_norm = normalize_body_for_diff(&copy_note.body);
        let patch = DiffOptions::new()
            .set_context_len(0)
            .create_patch(&primary_norm, &copy_norm);
        let mut hunks = Vec::new();
        for hunk in patch.hunks() {
            let old_range = hunk.old_range();
            let start = if old_range.is_empty() {
                old_range.start()
            } else {
                old_range.start().saturating_sub(1)
            }
            .min(primary_lines.len());
            let end = (start + old_range.len()).min(primary_lines.len());
            let mut replacement = Vec::new();
            for line in hunk.lines() {
                match *line {
                    Line::Insert(s) | Line::Context(s) => {
                        replacement.push(strip_line_end(s).to_owned());
                    }
                    Line::Delete(_) => {}
                }
            }
            all_intervals.push((start, end));
            hunks.push(CopyHunk {
                start,
                end,
                replacement,
            });
        }
        per_copy_hunks.push(hunks);
    }

    // Merge overlapping or co-located intervals across all copies into ordered conflict regions.
    all_intervals.sort_unstable();
    let mut regions: Vec<(usize, usize)> = Vec::new();
    for (start, end) in all_intervals {
        if let Some(last) = regions.last_mut() {
            let overlaps = if last.0 == last.1 && start == end {
                start == last.0
            } else if last.0 == last.1 {
                start <= last.0 && last.0 <= end
            } else if start == end {
                last.0 <= start && start <= last.1
            } else {
                start < last.1
            };
            if overlaps {
                last.0 = last.0.min(start);
                last.1 = last.1.max(end);
                continue;
            }
        }
        regions.push((start, end));
    }

    let mut segments = Vec::new();
    let mut cursor = 0usize;
    let mut group_index = 0u32;

    for (reg_start, reg_end) in regions {
        if reg_start > cursor {
            segments.push(InlineConflictSegment::Unchanged {
                markdown: primary_lines[cursor..reg_start].join("\n"),
            });
        }

        let primary_slice = primary_lines[reg_start..reg_end].to_vec();
        let mut variants: Vec<InlineConflictVariant> = Vec::new();
        if !primary_slice.is_empty() {
            variants.push(InlineConflictVariant {
                device_index: 0,
                device_label: primary_label.to_owned(),
                lines: primary_slice.clone(),
                default_selected: true,
            });
        }

        for (copy_idx, ((_, label), hunks)) in copies.iter().zip(&per_copy_hunks).enumerate() {
            let reconstructed = reconstruct_region(&primary_lines, reg_start, reg_end, hunks);
            if reconstructed.is_empty() || reconstructed == primary_slice {
                continue;
            }
            // If another rival device produced the exact same lines here, merge labels rather than duplicating cards.
            if let Some(existing) = variants
                .iter_mut()
                .find(|v| v.device_index != 0 && v.lines == reconstructed)
            {
                if !existing
                    .device_label
                    .split(", ")
                    .any(|part| part == label.as_str())
                {
                    existing.device_label.push_str(", ");
                    existing.device_label.push_str(label);
                }
                continue;
            }
            let device_index = u32::try_from(copy_idx + 1).unwrap_or(u32::MAX);
            variants.push(InlineConflictVariant {
                device_index,
                device_label: label.clone(),
                lines: reconstructed,
                default_selected: false,
            });
        }

        // If only a single non-empty variant exists (pure addition or pure deletion), default it checked
        // so saving without changes preserves content cleanly while letting the user uncheck to drop it.
        if variants.len() == 1 {
            variants[0].default_selected = true;
        }

        if !variants.is_empty() {
            segments.push(InlineConflictSegment::Conflict {
                group_index,
                variants,
            });
            group_index = group_index.saturating_add(1);
        }

        cursor = reg_end;
    }

    if cursor < primary_lines.len() {
        segments.push(InlineConflictSegment::Unchanged {
            markdown: primary_lines[cursor..].join("\n"),
        });
    }

    let mut revision = blake3::Hasher::new();
    for note in std::iter::once(primary).chain(copies.iter().map(|(n, _)| *n)) {
        revision.update(note.id().to_string().as_bytes());
        revision.update(&note.content_hash);
    }
    InlineConflictView {
        note_id: primary.id(),
        revision: revision.finalize().to_hex().to_string(),
        conflict_note_ids: copies.iter().map(|(n, _)| n.id()).collect(),
        segments,
    }
}

fn reconstruct_region(
    primary_lines: &[String],
    reg_start: usize,
    reg_end: usize,
    hunks: &[CopyHunk],
) -> Vec<String> {
    let mut out = Vec::new();
    let mut pos = reg_start;
    for hunk in hunks {
        let belongs = if hunk.start == hunk.end {
            if reg_start == reg_end {
                hunk.start == reg_start
            } else {
                hunk.start >= reg_start && hunk.start <= reg_end
            }
        } else {
            hunk.start >= reg_start && hunk.end <= reg_end
        };
        if !belongs {
            continue;
        }
        if hunk.start > pos {
            out.extend_from_slice(&primary_lines[pos..hunk.start]);
        }
        out.extend(hunk.replacement.iter().cloned());
        pos = hunk.end.max(pos);
    }
    if pos < reg_end {
        out.extend_from_slice(&primary_lines[pos..reg_end]);
    }
    out
}

/// Selection for a single differing block when assembling a merged note.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictBlockChoice {
    /// Keep the current (primary) note's lines for this block.
    Current,
    /// Keep the conflict copy's lines for this block.
    Other,
    /// Keep the current lines followed by the conflict copy's lines.
    Both,
}

/// One differing region between the current note and its conflict copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConflictDiffBlock {
    /// 1-based line number in the current note where this difference begins.
    pub line_number: u32,
    /// Optional single unchanged line immediately before this block for orientation.
    pub context_before: Option<String>,
    /// Optional single unchanged line immediately after this block for orientation.
    pub context_after: Option<String>,
    /// Lines present in the current note for this block (empty if added only in Other).
    pub current_lines: Vec<String>,
    /// Lines present in the conflict copy for this block (empty if present only in Current).
    pub other_lines: Vec<String>,
}

/// Difference in a non-body metadata field (title, tags, pinned, or done).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConflictFieldDiff {
    /// Human-readable field name (`"Title"`, `"Tags"`, `"Pinned"`, `"Status"`).
    pub field: String,
    /// Value on the current note.
    pub current_value: String,
    /// Value on the conflict copy.
    pub other_value: String,
}

/// Structured A/B diff between the current primary note and its conflict copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConflictDiff {
    /// Last-updated UTC timestamp of the current (primary) note.
    pub current_updated_at: DateTime<Utc>,
    /// Last-updated UTC timestamp of the conflict copy.
    pub other_updated_at: DateTime<Utc>,
    /// Metadata fields that differ between the two copies (empty if all match).
    pub field_diffs: Vec<ConflictFieldDiff>,
    /// Ordered differing body blocks (each selectable as Current, Other, or Both).
    pub blocks: Vec<ConflictDiffBlock>,
    /// Unchanged line slices before, between, and after `blocks` (`len == blocks.len() + 1`).
    pub unchanged_segments: Vec<Vec<String>>,
    /// Non-duplicating draft used when the user opens the optional manual editor.
    pub suggested_merge: String,
}

impl ConflictDiff {
    /// Assembles the full merged note body from per-block selections without duplicating
    /// unchanged lines. Unspecified trailing choices default to `ConflictBlockChoice::Current`.
    #[must_use]
    pub fn assemble_merge(&self, choices: &[ConflictBlockChoice]) -> String {
        let mut out: Vec<&str> = Vec::new();
        for (idx, block) in self.blocks.iter().enumerate() {
            if let Some(seg) = self.unchanged_segments.get(idx) {
                out.extend(seg.iter().map(String::as_str));
            }
            match choices
                .get(idx)
                .copied()
                .unwrap_or(ConflictBlockChoice::Current)
            {
                ConflictBlockChoice::Current => {
                    out.extend(block.current_lines.iter().map(String::as_str));
                }
                ConflictBlockChoice::Other => {
                    out.extend(block.other_lines.iter().map(String::as_str));
                }
                ConflictBlockChoice::Both => {
                    out.extend(block.current_lines.iter().map(String::as_str));
                    out.extend(block.other_lines.iter().map(String::as_str));
                }
            }
        }
        if let Some(tail) = self.unchanged_segments.get(self.blocks.len()) {
            out.extend(tail.iter().map(String::as_str));
        }
        out.join("\n")
    }
}

/// Returns a human-friendly label for the rival conflict copy, avoiding showing the
/// local device's own name when a conflict copy detected on another peer synced back.
#[must_use]
pub fn conflict_other_label(peer_name: Option<&str>, local_device_name: &str) -> String {
    if let Some(name) = peer_name.map(str::trim).filter(|s| !s.is_empty())
        && slugify_title(name) != slugify_title(local_device_name)
    {
        return name.to_owned();
    }
    "Conflict copy".to_owned()
}

/// Computes a structured per-block A/B diff and non-duplicating merge draft between `current`
/// (the primary note) and `other` (the conflict copy).
#[must_use]
pub fn diff_notes(current: &Note, other: &Note) -> ConflictDiff {
    let field_diffs = diff_metadata(current, other);
    let cur_norm = normalize_body_for_diff(&current.body);
    let oth_norm = normalize_body_for_diff(&other.body);

    let cur_lines: Vec<String> = if cur_norm.is_empty() {
        Vec::new()
    } else {
        cur_norm.lines().map(ToOwned::to_owned).collect()
    };

    let patch = DiffOptions::new()
        .set_context_len(0)
        .create_patch(&cur_norm, &oth_norm);

    let mut blocks = Vec::new();
    let mut unchanged_segments = Vec::with_capacity(patch.hunks().len() + 1);
    let mut cursor = 0usize;

    for hunk in patch.hunks() {
        let old_range = hunk.old_range();
        let start_idx = if old_range.is_empty() {
            old_range.start()
        } else {
            old_range.start().saturating_sub(1)
        }
        .min(cur_lines.len());
        let end_idx = (start_idx + old_range.len()).min(cur_lines.len());

        let seg = if start_idx > cursor {
            cur_lines[cursor..start_idx].to_vec()
        } else {
            Vec::new()
        };
        unchanged_segments.push(seg);

        let mut current_lines = Vec::new();
        let mut other_lines = Vec::new();
        for line in hunk.lines() {
            match *line {
                Line::Insert(s) => other_lines.push(strip_line_end(s).to_owned()),
                Line::Delete(s) | Line::Context(s) => {
                    current_lines.push(strip_line_end(s).to_owned());
                }
            }
        }

        let context_before = start_idx
            .checked_sub(1)
            .and_then(|i| cur_lines.get(i))
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);
        let context_after = cur_lines
            .get(end_idx)
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);

        let display_line = if old_range.is_empty() {
            start_idx + 1
        } else {
            old_range.start()
        };

        blocks.push(ConflictDiffBlock {
            line_number: u32::try_from(display_line).unwrap_or(u32::MAX),
            context_before,
            context_after,
            current_lines,
            other_lines,
        });

        cursor = end_idx;
    }

    let tail = if cursor < cur_lines.len() {
        cur_lines[cursor..].to_vec()
    } else {
        Vec::new()
    };
    unchanged_segments.push(tail);

    let default_choices: Vec<ConflictBlockChoice> = blocks
        .iter()
        .map(
            |b| match (b.current_lines.is_empty(), b.other_lines.is_empty()) {
                (true, false) => ConflictBlockChoice::Other,
                (false, true) => ConflictBlockChoice::Current,
                _ => ConflictBlockChoice::Both,
            },
        )
        .collect();

    let mut diff = ConflictDiff {
        current_updated_at: current.frontmatter.updated_at,
        other_updated_at: other.frontmatter.updated_at,
        field_diffs,
        blocks,
        unchanged_segments,
        suggested_merge: String::new(),
    };
    diff.suggested_merge = diff.assemble_merge(&default_choices);
    diff
}

fn diff_metadata(current: &Note, other: &Note) -> Vec<ConflictFieldDiff> {
    let mut diffs = Vec::new();
    let cur_title = current.frontmatter.title.trim();
    let oth_title = other.frontmatter.title.trim();
    if cur_title != oth_title {
        diffs.push(ConflictFieldDiff {
            field: "Title".to_owned(),
            current_value: if cur_title.is_empty() {
                "Untitled".to_owned()
            } else {
                cur_title.to_owned()
            },
            other_value: if oth_title.is_empty() {
                "Untitled".to_owned()
            } else {
                oth_title.to_owned()
            },
        });
    }
    if current.frontmatter.tags != other.frontmatter.tags {
        let fmt_tags = |tags: &[String]| {
            if tags.is_empty() {
                "None".to_owned()
            } else {
                tags.iter()
                    .map(|t| format!("#{t}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            }
        };
        diffs.push(ConflictFieldDiff {
            field: "Tags".to_owned(),
            current_value: fmt_tags(&current.frontmatter.tags),
            other_value: fmt_tags(&other.frontmatter.tags),
        });
    }
    if current.frontmatter.pinned != other.frontmatter.pinned {
        diffs.push(ConflictFieldDiff {
            field: "Pinned".to_owned(),
            current_value: if current.frontmatter.pinned {
                "Yes".to_owned()
            } else {
                "No".to_owned()
            },
            other_value: if other.frontmatter.pinned {
                "Yes".to_owned()
            } else {
                "No".to_owned()
            },
        });
    }
    if current.frontmatter.done != other.frontmatter.done {
        diffs.push(ConflictFieldDiff {
            field: "Status".to_owned(),
            current_value: if current.frontmatter.done {
                "Archived".to_owned()
            } else {
                "Active".to_owned()
            },
            other_value: if other.frontmatter.done {
                "Archived".to_owned()
            } else {
                "Active".to_owned()
            },
        });
    }
    diffs
}

fn normalize_body_for_diff(body: &str) -> String {
    let lf = body.replace("\r\n", "\n");
    let trimmed = lf.trim_end_matches('\n');
    if trimmed.is_empty() {
        String::new()
    } else {
        format!("{trimmed}\n")
    }
}

fn strip_line_end(line: &str) -> &str {
    line.trim_end_matches(['\r', '\n'])
}

#[cfg(test)]
mod tests {
    use aeronote_domain::{Frontmatter, NoteKind};
    use chrono::DateTime;

    use super::*;

    fn make_note(title: &str, body: &str, tags: &[&str], pinned: bool, done: bool) -> Note {
        let ts = DateTime::from_timestamp(1_700_000_000, 0).expect("ts");
        let mut fm = Frontmatter::new(
            title.to_owned(),
            tags.iter().map(|s| (*s).to_owned()).collect(),
            ts,
        );
        fm.pinned = pinned;
        fm.done = done;
        Note {
            frontmatter: fm,
            body: body.to_owned(),
            filename: "note.md".to_owned(),
            kind: NoteKind::PublicMd,
            content_hash: [0u8; 32],
        }
    }

    #[test]
    fn per_block_selection_assembles_exact_mix_without_duplicating_unchanged_lines() {
        let cur = make_note(
            "Tasks",
            "Header\n- [x] A1\nMiddle\n- [x] B1\nFooter",
            &[],
            false,
            false,
        );
        let oth = make_note(
            "Tasks",
            "Header\n- [ ] A2\nMiddle\n- [ ] B2\nFooter",
            &[],
            false,
            false,
        );
        let diff = diff_notes(&cur, &oth);

        assert_eq!(diff.field_diffs, Vec::new());
        assert_eq!(diff.blocks.len(), 2);
        assert_eq!(diff.blocks[0].line_number, 2);
        assert_eq!(diff.blocks[0].context_before.as_deref(), Some("Header"));
        assert_eq!(diff.blocks[0].context_after.as_deref(), Some("Middle"));
        assert_eq!(diff.blocks[0].current_lines, vec!["- [x] A1"]);
        assert_eq!(diff.blocks[0].other_lines, vec!["- [ ] A2"]);

        assert_eq!(
            diff.assemble_merge(&[ConflictBlockChoice::Current, ConflictBlockChoice::Current]),
            "Header\n- [x] A1\nMiddle\n- [x] B1\nFooter"
        );
        assert_eq!(
            diff.assemble_merge(&[ConflictBlockChoice::Other, ConflictBlockChoice::Other]),
            "Header\n- [ ] A2\nMiddle\n- [ ] B2\nFooter"
        );
        assert_eq!(
            diff.assemble_merge(&[ConflictBlockChoice::Current, ConflictBlockChoice::Other]),
            "Header\n- [x] A1\nMiddle\n- [ ] B2\nFooter"
        );
        assert_eq!(
            diff.assemble_merge(&[ConflictBlockChoice::Both, ConflictBlockChoice::Current]),
            "Header\n- [x] A1\n- [ ] A2\nMiddle\n- [x] B1\nFooter"
        );
    }

    #[test]
    fn pure_addition_block_keeps_current_empty_and_merges_cleanly() {
        let cur = make_note("List", "1. one\n2. two\n", &[], false, false);
        let oth = make_note("List", "1. one\n2. two\n3. three\n", &[], false, false);
        let diff = diff_notes(&cur, &oth);

        assert_eq!(diff.blocks.len(), 1);
        assert_eq!(diff.blocks[0].current_lines, Vec::<String>::new());
        assert_eq!(diff.blocks[0].other_lines, vec!["3. three"]);
        assert_eq!(diff.blocks[0].context_before.as_deref(), Some("2. two"));
        assert_eq!(
            diff.assemble_merge(&[ConflictBlockChoice::Current]),
            "1. one\n2. two"
        );
        assert_eq!(
            diff.assemble_merge(&[ConflictBlockChoice::Other]),
            "1. one\n2. two\n3. three"
        );
        assert_eq!(diff.suggested_merge, "1. one\n2. two\n3. three");
    }

    #[test]
    fn identical_bodies_produce_empty_blocks_and_single_copy_merge() {
        let cur = make_note("Same", "line 1\nline 2", &["work"], true, false);
        let oth = make_note("Same", "line 1\r\nline 2\r\n", &["work"], true, false);
        let diff = diff_notes(&cur, &oth);

        assert_eq!(diff.field_diffs, Vec::new());
        assert_eq!(diff.blocks, Vec::new());
        assert_eq!(diff.suggested_merge, "line 1\nline 2");
    }

    #[test]
    fn metadata_diffs_and_other_label_avoid_self_device_name() {
        let cur = make_note("Old", "same\n", &["a"], false, false);
        let oth = make_note("New", "same\n", &["a", "b"], true, true);
        let diff = diff_notes(&cur, &oth);

        assert_eq!(diff.field_diffs.len(), 4);
        assert_eq!(diff.blocks, Vec::new());
        assert_eq!(
            conflict_other_label(Some("silver-ocelot"), "Silver Ocelot"),
            "Conflict copy"
        );
        assert_eq!(
            conflict_other_label(Some("soulis-cachyos"), "Silver Ocelot"),
            "soulis-cachyos"
        );
        let status_diff = diff
            .field_diffs
            .iter()
            .find(|d| d.field == "Status")
            .expect("status diff");
        assert_eq!(status_diff.current_value, "Active");
        assert_eq!(status_diff.other_value, "Archived");
    }

    #[test]
    fn inline_conflict_view_supports_three_way_pure_add_delete_and_dynamic_selection() {
        let primary = make_note(
            "Groceries",
            "Header\n- Milk\nMiddle\n- Soda\nFooter",
            &["home"],
            false,
            false,
        );
        let pixel = make_note(
            "Groceries",
            "Header\n- Oat milk\nMiddle\nFooter\n- Matcha",
            &["home", "errands"],
            false,
            false,
        );
        let laptop = make_note(
            "Groceries",
            "Header\n- Almond milk\nMiddle\n- Soda\nFooter",
            &["home"],
            false,
            false,
        );

        let view = build_inline_conflict_view(
            &primary,
            "This device",
            &[
                (&pixel, "Pixel 9".to_owned()),
                (&laptop, "Work Laptop".to_owned()),
            ],
        );

        let conflict_groups: Vec<_> = view
            .segments
            .iter()
            .filter_map(|s| match s {
                InlineConflictSegment::Conflict { variants, .. } => Some(variants),
                InlineConflictSegment::Unchanged { .. } => None,
            })
            .collect();
        assert_eq!(conflict_groups.len(), 3);
        // Group 0: 3-way collision on Milk / Oat milk / Almond milk
        assert_eq!(conflict_groups[0].len(), 3);
        assert_eq!(conflict_groups[0][0].device_label, "This device");
        assert_eq!(conflict_groups[0][1].device_label, "Pixel 9");
        assert_eq!(conflict_groups[0][2].device_label, "Work Laptop");
        // Group 1: Pixel 9 deleted `- Soda` -> only non-empty primary variant shown
        assert_eq!(conflict_groups[1].len(), 1);
        assert_eq!(conflict_groups[1][0].lines, vec!["- Soda"]);
        assert!(conflict_groups[1][0].default_selected);
        // Group 2: Pixel 9 appended `- Matcha` -> only non-empty Pixel 9 variant shown
        assert_eq!(conflict_groups[2].len(), 1);
        assert_eq!(conflict_groups[2][0].device_label, "Pixel 9");
        assert_eq!(conflict_groups[2][0].lines, vec!["- Matcha"]);
        assert!(conflict_groups[2][0].default_selected);

        // User chooses Oat milk + Almond milk, drops Soda, keeps Matcha
        let assembled = view.assemble(&[vec![false, true, true], vec![false], vec![true]]);
        assert_eq!(
            assembled,
            "Header\n- Oat milk\n- Almond milk\nMiddle\nFooter\n- Matcha"
        );
    }
}
