use crate::{AeroNoteEngine, engine::now_whole_secs};
use aeronote_domain::{EngineEvent, NoteId};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoteAction {
    Archive,
    Unarchive,
    Trash,
    EmptyArchive,
}

#[derive(Clone, Debug)]
enum UndoEntry {
    Archive {
        id: NoteId,
        previous_done: bool,
        previous_pinned: bool,
        expected_hash: [u8; 32],
    },
    Trash(String),
}

/// In-memory undo receipt for archive/trash actions. Never holds note bodies or private titles.
#[derive(Clone, Debug, Default)]
pub struct ActionReceipt {
    entries: Vec<UndoEntry>,
    pub skipped: usize,
}

impl ActionReceipt {
    #[must_use]
    pub fn count(&self) -> usize {
        self.entries.len()
    }
}

impl AeroNoteEngine {
    /// Applies a single or bulk archive/trash action to `ids`, rechecking scope and conflict
    /// status under the write lock before modifying each note.
    #[must_use]
    pub fn apply_note_action(
        &self,
        ids: &[NoteId],
        action: NoteAction,
        private: bool,
    ) -> ActionReceipt {
        let mut receipt = ActionReceipt::default();
        for &id in ids {
            let _write = self.inner.writes.lock();
            let Ok(note) = self.get_note(id) else {
                continue;
            };
            if note.is_private() != private || note.frontmatter.conflict_of.is_some() {
                continue;
            }
            let was_done = note.frontmatter.done;
            match action {
                NoteAction::EmptyArchive | NoteAction::Trash => {
                    if action == NoteAction::EmptyArchive
                        && (!was_done || self.has_conflicts(id).unwrap_or(true))
                    {
                        continue;
                    }
                    if let Ok(key) = self.trash_note(id) {
                        receipt.entries.push(UndoEntry::Trash(key));
                    }
                }
                NoteAction::Archive | NoteAction::Unarchive => {
                    let target_done = action == NoteAction::Archive;
                    if was_done != target_done
                        && let Ok(updated) = self.toggle_done(id)
                    {
                        receipt.entries.push(UndoEntry::Archive {
                            id,
                            previous_done: was_done,
                            previous_pinned: note.frontmatter.pinned,
                            expected_hash: updated.content_hash,
                        });
                    }
                }
            }
        }
        receipt.skipped = ids.len() - receipt.count();
        receipt
    }

    /// Reverts a previous archive/trash receipt and returns how many notes were restored.
    /// Skips any note that was modified after the original action.
    #[must_use]
    pub fn undo_note_action(&self, receipt: &ActionReceipt) -> usize {
        let mut restored = 0;
        for entry in &receipt.entries {
            let _write = self.inner.writes.lock();
            match entry {
                UndoEntry::Trash(key) => {
                    if self.restore_trash(key).is_err() {
                        continue;
                    }
                }
                UndoEntry::Archive {
                    id,
                    previous_done,
                    previous_pinned,
                    expected_hash,
                } => {
                    let Ok(mut note) = self.get_note(*id) else {
                        continue;
                    };
                    if note.content_hash != *expected_hash
                        || note.frontmatter.done == *previous_done
                    {
                        continue;
                    }
                    note.frontmatter.done = *previous_done;
                    note.frontmatter.pinned = *previous_pinned;
                    note.frontmatter.updated_at = now_whole_secs();
                    if self.persist_note(&mut note).is_err() {
                        continue;
                    }
                    self.emit(EngineEvent::NoteUpdated { id: *id });
                }
            }
            restored += 1;
        }
        restored
    }
}
