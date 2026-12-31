use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Mutex;

use aeronote_domain::{
    ConflictRecord, DomainError, DomainResult, Hlc, Note, NoteFilter, NoteId, NoteKind, NoteSort,
    NoteSummary, SearchHit, SyncEntry, SyncMetadataStore, parse_checklist_items,
};
use chrono::{DateTime, Utc};
use rusqlite::{Connection, OptionalExtension, params};

/// Disposable SQLite WAL + FTS5 derived index and sync metadata store (`.aeronote/index.db`).
///
/// **Security invariant:** Plaintext of Private Vault notes is NEVER written into
/// `index.db`. Only public `.md` notes are indexed in `notes` / `notes_fts`; private
/// notes only store opaque ciphertext metadata (`id`, `filename`, `content_hash`, `hlc`)
/// in `sync_meta`.
#[derive(Debug)]
pub struct IndexDb {
    conn: Mutex<Connection>,
}

impl IndexDb {
    /// Opens (or creates) `.aeronote/index.db` in WAL mode and applies schema migrations.
    pub fn open(db_path: &Path) -> DomainResult<Self> {
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| {
                DomainError::StorageFailure(format!("failed to create index directory: {e}"))
            })?;
        }
        let conn = Connection::open(db_path)
            .map_err(|e| DomainError::StorageFailure(format!("failed to open index.db: {e}")))?;

        conn.execute_batch(
            "
            PRAGMA journal_mode = WAL;
            PRAGMA synchronous = NORMAL;
            PRAGMA busy_timeout = 5000;
            PRAGMA foreign_keys = ON;

            CREATE TABLE IF NOT EXISTS notes (
                id TEXT PRIMARY KEY,
                filename TEXT NOT NULL UNIQUE,
                title TEXT NOT NULL,
                body TEXT NOT NULL,
                tags_json TEXT NOT NULL,
                tags_text TEXT NOT NULL,
                done INTEGER NOT NULL,
                pinned INTEGER NOT NULL,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL,
                conflict_of TEXT,
                content_hash BLOB NOT NULL,
                preview TEXT NOT NULL,
                task_done INTEGER NOT NULL,
                task_total INTEGER NOT NULL
            );

            CREATE VIRTUAL TABLE IF NOT EXISTS notes_fts USING fts5(
                id UNINDEXED,
                title,
                body,
                tags,
                filename,
                tokenize = 'unicode61',
                prefix = '2 3'
            );

            CREATE TABLE IF NOT EXISTS sync_meta (
                id TEXT PRIMARY KEY,
                kind TEXT NOT NULL,
                filename TEXT NOT NULL,
                content_hash BLOB NOT NULL,
                hlc_physical_ms INTEGER NOT NULL,
                hlc_logical INTEGER NOT NULL,
                hlc_node_id INTEGER NOT NULL,
                is_deleted INTEGER NOT NULL,
                base_snapshot BLOB,
                updated_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS attachment_orphans (
                rel_path TEXT PRIMARY KEY,
                orphaned_since TEXT NOT NULL
            );

            CREATE INDEX IF NOT EXISTS idx_notes_updated ON notes(updated_at DESC);
            CREATE INDEX IF NOT EXISTS idx_notes_conflict ON notes(conflict_of);
            CREATE INDEX IF NOT EXISTS idx_sync_meta_deleted ON sync_meta(is_deleted, hlc_physical_ms);
            ",
        )
        .map_err(|e| DomainError::StorageFailure(format!("failed to initialize schema: {e}")))?;

        if !conn.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info('notes') WHERE name='agent_written')",[],|row|row.get::<_,bool>(0)).map_err(|e|DomainError::StorageFailure(e.to_string()))? {
            conn.execute("ALTER TABLE notes ADD COLUMN agent_written INTEGER NOT NULL DEFAULT 0",[]).map_err(|e|DomainError::StorageFailure(e.to_string()))?;
        }
        // Refresh cached previews for notes previously indexed as `"Empty note"` (e.g. code-only
        // notes before `extract_preview` fell back to fenced code lines).
        let stale_previews: Vec<(String, String)> = {
            let mut stmt = conn
                .prepare(
                    "SELECT id, body FROM notes WHERE preview = 'Empty note' AND TRIM(body) != ''",
                )
                .map_err(|e| DomainError::StorageFailure(e.to_string()))?;
            let rows = stmt
                .query_map([], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })
                .map_err(|e| DomainError::StorageFailure(e.to_string()))?;
            rows.collect::<Result<Vec<_>, _>>()
                .map_err(|e| DomainError::StorageFailure(e.to_string()))?
        };
        for (id, body) in stale_previews {
            let preview = aeronote_domain::extract_preview(&body);
            if preview != "Empty note" {
                conn.execute(
                    "UPDATE notes SET preview = ?1 WHERE id = ?2",
                    params![preview, id],
                )
                .map_err(|e| DomainError::StorageFailure(e.to_string()))?;
            }
        }
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    fn lock_conn(&self) -> DomainResult<std::sync::MutexGuard<'_, Connection>> {
        self.conn
            .lock()
            .map_err(|_| DomainError::StorageFailure("index.db mutex poisoned".to_owned()))
    }

    /// Clears all indexed public notes in preparation for a clean disk rebuild.
    pub fn clear_public_notes(&self) -> DomainResult<()> {
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction()
            .map_err(|e| DomainError::StorageFailure(format!("tx begin failed: {e}")))?;
        tx.execute("DELETE FROM notes", [])
            .map_err(|e| DomainError::StorageFailure(format!("clear notes failed: {e}")))?;
        tx.execute("DELETE FROM notes_fts", [])
            .map_err(|e| DomainError::StorageFailure(format!("clear fts failed: {e}")))?;
        tx.commit()
            .map_err(|e| DomainError::StorageFailure(format!("tx commit failed: {e}")))?;
        Ok(())
    }

    /// Inserts or updates a public `.md` note in `notes` and `notes_fts`.
    pub fn upsert_public_note(&self, note: &Note) -> DomainResult<()> {
        if note.is_private() {
            return Err(DomainError::AccessDenied(
                "private notes must never be indexed in unencrypted index.db".to_owned(),
            ));
        }

        let summary = note.to_summary();
        let tags_json = serde_json::to_string(&summary.tags)
            .map_err(|e| DomainError::StorageFailure(format!("failed to encode tags json: {e}")))?;
        let tags_text = summary.tags.join(" ");
        let id_str = summary.id.to_string();
        let conflict_str = summary.conflict_of.map(|c| c.to_string());
        let created_str = summary.created_at.to_rfc3339();
        let updated_str = summary.updated_at.to_rfc3339();
        let task_done = i64::try_from(summary.task_done).unwrap_or(0);
        let task_total = i64::try_from(summary.task_total).unwrap_or(0);

        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction()
            .map_err(|e| DomainError::StorageFailure(format!("tx begin failed: {e}")))?;

        // Remove any stale row holding the same filename under a different ID.
        tx.execute(
            "DELETE FROM notes_fts WHERE id IN (SELECT id FROM notes WHERE filename = ?1 AND id != ?2)",
            params![&summary.filename, &id_str],
        )
        .map_err(|e| DomainError::StorageFailure(format!("fts filename cleanup failed: {e}")))?;
        tx.execute(
            "DELETE FROM notes WHERE filename = ?1 AND id != ?2",
            params![&summary.filename, &id_str],
        )
        .map_err(|e| DomainError::StorageFailure(format!("notes filename cleanup failed: {e}")))?;

        tx.execute(
            "
            INSERT INTO notes (
                id, filename, title, body, tags_json, tags_text,
                done, pinned, created_at, updated_at, conflict_of,
                content_hash, preview, task_done, task_total, agent_written
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)
            ON CONFLICT(id) DO UPDATE SET
                filename = excluded.filename,
                title = excluded.title,
                body = excluded.body,
                tags_json = excluded.tags_json,
                tags_text = excluded.tags_text,
                done = excluded.done,
                pinned = excluded.pinned,
                created_at = excluded.created_at,
                updated_at = excluded.updated_at,
                conflict_of = excluded.conflict_of,
                content_hash = excluded.content_hash,
                preview = excluded.preview,
                task_done = excluded.task_done,
                task_total = excluded.task_total, agent_written=excluded.agent_written
            ",
            params![
                &id_str,
                &summary.filename,
                &summary.title,
                &note.body,
                &tags_json,
                &tags_text,
                i32::from(summary.done),
                i32::from(summary.pinned),
                &created_str,
                &updated_str,
                conflict_str.as_deref(),
                note.content_hash.as_slice(),
                &summary.preview,
                task_done,
                task_total,
                summary.agent_written,
            ],
        )
        .map_err(|e| DomainError::StorageFailure(format!("upsert note failed: {e}")))?;

        tx.execute("DELETE FROM notes_fts WHERE id = ?1", params![&id_str])
            .map_err(|e| DomainError::StorageFailure(format!("fts delete failed: {e}")))?;
        tx.execute(
            "INSERT INTO notes_fts (id, title, body, tags, filename) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                &id_str,
                &summary.title,
                &note.body,
                &tags_text,
                &summary.filename
            ],
        )
        .map_err(|e| DomainError::StorageFailure(format!("fts insert failed: {e}")))?;

        tx.commit()
            .map_err(|e| DomainError::StorageFailure(format!("tx commit failed: {e}")))?;
        Ok(())
    }

    /// Removes a public note from `notes` and `notes_fts`.
    pub fn remove_public_note(&self, id: NoteId) -> DomainResult<()> {
        let id_str = id.to_string();
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction()
            .map_err(|e| DomainError::StorageFailure(format!("tx begin failed: {e}")))?;
        tx.execute("DELETE FROM notes_fts WHERE id = ?1", params![&id_str])
            .map_err(|e| DomainError::StorageFailure(format!("fts delete failed: {e}")))?;
        tx.execute("DELETE FROM notes WHERE id = ?1", params![&id_str])
            .map_err(|e| DomainError::StorageFailure(format!("notes delete failed: {e}")))?;
        tx.commit()
            .map_err(|e| DomainError::StorageFailure(format!("tx commit failed: {e}")))?;
        Ok(())
    }

    /// Returns a map of every indexed public `NoteId` to its current vault-relative filename.
    pub fn list_public_filenames(&self) -> DomainResult<std::collections::HashMap<NoteId, String>> {
        let conn = self.lock_conn()?;
        let mut stmt = conn
            .prepare("SELECT id, filename FROM notes")
            .map_err(|e| DomainError::StorageFailure(format!("filename map prepare: {e}")))?;
        let rows = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|e| DomainError::StorageFailure(format!("filename map query: {e}")))?;
        let mut map = std::collections::HashMap::new();
        for row in rows {
            let (id_str, filename) =
                row.map_err(|e| DomainError::StorageFailure(format!("filename map row: {e}")))?;
            if let Ok(id) = id_str.parse::<NoteId>() {
                map.insert(id, filename);
            }
        }
        Ok(map)
    }

    /// Resolves a public note's vault-relative filename from its `NoteId`.
    pub fn filename_for_id(&self, id: NoteId) -> DomainResult<Option<String>> {
        let conn = self.lock_conn()?;
        conn.query_row(
            "SELECT filename FROM notes WHERE id = ?1",
            params![id.to_string()],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| DomainError::StorageFailure(format!("filename lookup failed: {e}")))
    }

    /// Resolves a public note's `NoteId` from its vault-relative filename.
    pub fn id_for_filename(&self, filename: &str) -> DomainResult<Option<NoteId>> {
        let conn = self.lock_conn()?;
        let id_str: Option<String> = conn
            .query_row(
                "SELECT id FROM notes WHERE filename = ?1",
                params![filename],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| DomainError::StorageFailure(format!("id lookup failed: {e}")))?;
        id_str.map(|s| s.parse()).transpose()
    }

    /// Lists indexed public notes applying `filter` and `sort`.
    ///
    /// Unresolved conflict copies whose primary parent note still exists are folded under
    /// their parent (`has_conflict = true`) instead of duplicating entries in the note list.
    pub fn list_public(&self, filter: &NoteFilter) -> DomainResult<Vec<NoteSummary>> {
        let conn = self.lock_conn()?;
        let mut stmt = conn
            .prepare(
                "SELECT n.id, n.filename, n.title, n.body, n.tags_json, n.done, n.pinned,
                        n.created_at, n.updated_at, n.conflict_of, n.preview, n.task_done,
                        n.task_total, n.agent_written,
                        EXISTS(SELECT 1 FROM notes c WHERE c.conflict_of = n.id) AS has_conflict
                 FROM notes n
                 WHERE n.conflict_of IS NULL
                    OR NOT EXISTS(SELECT 1 FROM notes p WHERE p.id = n.conflict_of)",
            )
            .map_err(|e| DomainError::StorageFailure(format!("list prepare failed: {e}")))?;

        let rows = stmt
            .query_map([], row_to_summary)
            .map_err(|e| DomainError::StorageFailure(format!("list query failed: {e}")))?;

        let mut results = Vec::new();
        for row in rows {
            let summary =
                row.map_err(|e| DomainError::StorageFailure(format!("row decode failed: {e}")))?;
            if matches_filter(&summary, filter) {
                results.push(summary);
            }
        }

        sort_summaries(&mut results, filter.sort);
        if let Some(limit) = filter.limit {
            results.truncate(limit);
        }
        Ok(results)
    }

    /// Executes a ranked SQLite FTS5 full-text search across public notes.
    pub fn search_public(&self, query: &str, filter: &NoteFilter) -> DomainResult<Vec<SearchHit>> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            let list = self.list_public(filter)?;
            return Ok(list
                .into_iter()
                .map(|note| {
                    let snippet = note.preview.clone();
                    SearchHit {
                        note,
                        snippet,
                        score: 0.0,
                    }
                })
                .collect());
        }

        let Some(fts_query) = build_fts_query(trimmed) else {
            return Ok(Vec::new());
        };

        let conn = self.lock_conn()?;
        let mut stmt = conn
            .prepare(
                "SELECT n.id, n.filename, n.title, n.body, n.tags_json, n.done, n.pinned,
                        n.created_at, n.updated_at, n.conflict_of, n.preview, n.task_done,
                        n.task_total, n.agent_written,
                        EXISTS(SELECT 1 FROM notes c WHERE c.conflict_of = n.id) AS has_conflict,
                        snippet(notes_fts, 2, '[', ']', '…', 18) AS snip,
                        bm25(notes_fts, 10.0, 2.0, 5.0, 3.0) AS rank
                 FROM notes_fts
                 JOIN notes n ON n.id = notes_fts.id
                 WHERE notes_fts MATCH ?1
                   AND (n.conflict_of IS NULL
                        OR NOT EXISTS(SELECT 1 FROM notes p WHERE p.id = n.conflict_of))
                 ORDER BY rank ASC",
            )
            .map_err(|e| DomainError::StorageFailure(format!("fts prepare failed: {e}")))?;

        let rows = stmt
            .query_map(params![fts_query], |row| {
                let summary = row_to_summary(row)?;
                let snippet: String = row.get(15)?;
                let bm25: f64 = row.get(16)?;
                Ok((summary, snippet, -bm25))
            })
            .map_err(|e| DomainError::StorageFailure(format!("fts query failed: {e}")))?;

        let mut hits = Vec::new();
        for row in rows {
            let (summary, snippet, score) =
                row.map_err(|e| DomainError::StorageFailure(format!("fts row decode: {e}")))?;
            // Skip free-text query filter inside matches_filter since FTS already matched.
            let meta_filter = NoteFilter {
                query: None,
                ..filter.clone()
            };
            if matches_filter(&summary, &meta_filter) {
                let clean_snip = if snippet.trim().is_empty() {
                    summary.preview.clone()
                } else {
                    snippet
                };
                hits.push(SearchHit {
                    note: summary,
                    snippet: clean_snip,
                    score,
                });
            }
        }

        if let Some(limit) = filter.limit {
            hits.truncate(limit);
        }
        Ok(hits)
    }

    /// Returns all tags and counts across visible public notes, sorted descending by count.
    pub fn list_public_tags(&self) -> DomainResult<Vec<(String, usize)>> {
        let conn = self.lock_conn()?;
        let mut stmt = conn
            .prepare(
                "SELECT n.tags_json FROM notes n
                 WHERE n.conflict_of IS NULL
                    OR NOT EXISTS(SELECT 1 FROM notes p WHERE p.id = n.conflict_of)",
            )
            .map_err(|e| DomainError::StorageFailure(format!("tags query failed: {e}")))?;
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|e| DomainError::StorageFailure(format!("tags map failed: {e}")))?;

        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        for row in rows {
            let raw = row.map_err(|e| DomainError::StorageFailure(format!("tags row: {e}")))?;
            let tags: Vec<String> = serde_json::from_str(&raw).unwrap_or_default();
            for tag in tags {
                *counts.entry(tag).or_insert(0) += 1;
            }
        }
        let mut list: Vec<(String, usize)> = counts.into_iter().collect();
        list.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        Ok(list)
    }

    /// Lists unresolved public conflict copies recorded in the index.
    pub fn list_public_conflicts(&self) -> DomainResult<Vec<ConflictRecord>> {
        let conn = self.lock_conn()?;
        let mut stmt = conn
            .prepare(
                "SELECT c.id, c.conflict_of, c.filename, c.updated_at, o.filename
                 FROM notes c
                 LEFT JOIN notes o ON o.id = c.conflict_of
                 WHERE c.conflict_of IS NOT NULL
                 ORDER BY c.updated_at DESC",
            )
            .map_err(|e| DomainError::StorageFailure(format!("conflicts query failed: {e}")))?;

        let rows = stmt
            .query_map([], |row| {
                let conflict_id_str: String = row.get(0)?;
                let orig_id_str: String = row.get(1)?;
                let conflict_filename: String = row.get(2)?;
                let updated_str: String = row.get(3)?;
                let orig_filename: Option<String> = row.get(4)?;
                Ok((
                    conflict_id_str,
                    orig_id_str,
                    conflict_filename,
                    updated_str,
                    orig_filename,
                ))
            })
            .map_err(|e| DomainError::StorageFailure(format!("conflicts map failed: {e}")))?;

        let mut records = Vec::new();
        for row in rows {
            let (cid, oid, cfile, updated, ofile) =
                row.map_err(|e| DomainError::StorageFailure(format!("conflict row: {e}")))?;
            let conflict_note_id: NoteId = cid.parse()?;
            let original_note_id: NoteId = oid.parse()?;
            let detected_at = DateTime::parse_from_rfc3339(&updated)
                .map_or_else(|_| Utc::now(), |dt| dt.with_timezone(&Utc));
            let peer_name = parse_peer_name_from_conflict_filename(&cfile);
            records.push(ConflictRecord {
                conflict_note_id,
                original_note_id,
                original_filename: ofile.unwrap_or_default(),
                conflict_filename: cfile,
                kind: NoteKind::PublicMd,
                peer_name,
                detected_at,
            });
        }
        Ok(records)
    }

    /// Returns `(active_count, done_count, pinned_count, conflict_count)` for public notes.
    pub fn public_counts(&self) -> DomainResult<(usize, usize, usize, usize)> {
        let conn = self.lock_conn()?;
        let (active, done, pinned, conflicts): (i64, i64, i64, i64) = conn
            .query_row(
                "SELECT
                    COALESCE(SUM(CASE WHEN n.done = 0 AND (n.conflict_of IS NULL OR NOT EXISTS(SELECT 1 FROM notes p WHERE p.id = n.conflict_of)) THEN 1 ELSE 0 END), 0),
                    COALESCE(SUM(CASE WHEN n.done = 1 AND (n.conflict_of IS NULL OR NOT EXISTS(SELECT 1 FROM notes p WHERE p.id = n.conflict_of)) THEN 1 ELSE 0 END), 0),
                    COALESCE(SUM(CASE WHEN n.pinned = 1 AND (n.conflict_of IS NULL OR NOT EXISTS(SELECT 1 FROM notes p WHERE p.id = n.conflict_of)) THEN 1 ELSE 0 END), 0),
                    COALESCE(SUM(CASE WHEN n.conflict_of IS NOT NULL THEN 1 ELSE 0 END), 0)
                 FROM notes n",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .map_err(|e| DomainError::StorageFailure(format!("counts query failed: {e}")))?;
        Ok((
            usize::try_from(active).unwrap_or(0),
            usize::try_from(done).unwrap_or(0),
            usize::try_from(pinned).unwrap_or(0),
            usize::try_from(conflicts).unwrap_or(0),
        ))
    }

    /// Returns the highest persisted HLC across `sync_meta` so local clocks remain
    /// strictly monotonic across restarts.
    pub fn highest_hlc(&self) -> DomainResult<Option<Hlc>> {
        let conn = self.lock_conn()?;
        let row: Option<(i64, i64, i64)> = conn
            .query_row(
                "SELECT hlc_physical_ms, hlc_logical, hlc_node_id
                 FROM sync_meta
                 ORDER BY hlc_physical_ms DESC, hlc_logical DESC, hlc_node_id DESC
                 LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(|e| DomainError::StorageFailure(format!("highest_hlc failed: {e}")))?;
        Ok(row.map(|(phys, log, node)| Hlc {
            physical_ms: phys.cast_unsigned(),
            logical: u32::try_from(log).unwrap_or(0),
            node_id: node.cast_unsigned(),
        }))
    }

    /// Lists `(rel_path, orphaned_since)` timestamps for tracked unreferenced attachments.
    pub fn list_attachment_orphans(&self) -> DomainResult<BTreeMap<String, DateTime<Utc>>> {
        let conn = self.lock_conn()?;
        let mut stmt = conn
            .prepare("SELECT rel_path, orphaned_since FROM attachment_orphans")
            .map_err(|e| {
                DomainError::StorageFailure(format!("list_attachment_orphans prepare: {e}"))
            })?;
        let rows = stmt
            .query_map([], |row| {
                let rel: String = row.get(0)?;
                let since_str: String = row.get(1)?;
                Ok((rel, since_str))
            })
            .map_err(|e| {
                DomainError::StorageFailure(format!("list_attachment_orphans query: {e}"))
            })?;
        let mut out = BTreeMap::new();
        for row in rows {
            let (rel, since_str) = row.map_err(|e| {
                DomainError::StorageFailure(format!("list_attachment_orphans row: {e}"))
            })?;
            if let Ok(dt) = DateTime::parse_from_rfc3339(&since_str) {
                out.insert(rel, dt.with_timezone(&Utc));
            }
        }
        Ok(out)
    }

    /// Records when an attachment was first observed unreferenced (preserves any existing timestamp).
    pub fn mark_attachment_orphaned(
        &self,
        rel_path: &str,
        since: DateTime<Utc>,
    ) -> DomainResult<()> {
        let conn = self.lock_conn()?;
        conn.execute(
            "INSERT OR IGNORE INTO attachment_orphans (rel_path, orphaned_since) VALUES (?1, ?2)",
            params![rel_path, since.to_rfc3339()],
        )
        .map_err(|e| {
            DomainError::StorageFailure(format!("mark_attachment_orphaned failed: {e}"))
        })?;
        Ok(())
    }

    /// Clears the orphan timestamp for an attachment once referenced again or deleted.
    pub fn clear_attachment_orphan(&self, rel_path: &str) -> DomainResult<()> {
        let conn = self.lock_conn()?;
        conn.execute(
            "DELETE FROM attachment_orphans WHERE rel_path = ?1",
            params![rel_path],
        )
        .map_err(|e| DomainError::StorageFailure(format!("clear_attachment_orphan failed: {e}")))?;
        Ok(())
    }
}

impl SyncMetadataStore for IndexDb {
    fn list_sync_entries(&self) -> DomainResult<Vec<SyncEntry>> {
        let conn = self.lock_conn()?;
        let mut stmt = conn
            .prepare(
                "SELECT id, kind, filename, content_hash, hlc_physical_ms,
                        hlc_logical, hlc_node_id, is_deleted, base_snapshot
                 FROM sync_meta",
            )
            .map_err(|e| DomainError::StorageFailure(format!("list_sync_entries prepare: {e}")))?;
        let rows = stmt
            .query_map([], row_to_sync_entry)
            .map_err(|e| DomainError::StorageFailure(format!("list_sync_entries query: {e}")))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| DomainError::StorageFailure(format!("sync_meta row: {e}")))?);
        }
        Ok(out)
    }

    fn get_sync_entry(&self, id: NoteId) -> DomainResult<Option<SyncEntry>> {
        let conn = self.lock_conn()?;
        conn.query_row(
            "SELECT id, kind, filename, content_hash, hlc_physical_ms,
                    hlc_logical, hlc_node_id, is_deleted, base_snapshot
             FROM sync_meta WHERE id = ?1",
            params![id.to_string()],
            row_to_sync_entry,
        )
        .optional()
        .map_err(|e| DomainError::StorageFailure(format!("get_sync_entry failed: {e}")))
    }

    fn upsert_sync_entry(&self, entry: &SyncEntry) -> DomainResult<()> {
        let conn = self.lock_conn()?;
        let kind_str = match entry.kind {
            NoteKind::PublicMd => "public_md",
            NoteKind::PrivateEnc => "private_enc",
            NoteKind::PublicAttachment => "public_attachment",
            NoteKind::PrivateAttachment => "private_attachment",
        };
        conn.execute(
            "
            INSERT INTO sync_meta (
                id, kind, filename, content_hash, hlc_physical_ms,
                hlc_logical, hlc_node_id, is_deleted, base_snapshot, updated_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
            ON CONFLICT(id) DO UPDATE SET
                kind = excluded.kind,
                filename = excluded.filename,
                content_hash = excluded.content_hash,
                hlc_physical_ms = excluded.hlc_physical_ms,
                hlc_logical = excluded.hlc_logical,
                hlc_node_id = excluded.hlc_node_id,
                is_deleted = excluded.is_deleted,
                base_snapshot = excluded.base_snapshot,
                updated_at = excluded.updated_at
            ",
            params![
                entry.id.to_string(),
                kind_str,
                &entry.filename,
                entry.content_hash.as_slice(),
                entry.hlc.physical_ms.cast_signed(),
                i64::from(entry.hlc.logical),
                entry.hlc.node_id.cast_signed(),
                i32::from(entry.is_deleted),
                entry.base_snapshot.as_deref(),
                Utc::now().to_rfc3339(),
            ],
        )
        .map_err(|e| DomainError::StorageFailure(format!("upsert_sync_entry failed: {e}")))?;
        Ok(())
    }

    fn prune_tombstones_before(&self, cutoff_physical_ms: u64) -> DomainResult<usize> {
        let conn = self.lock_conn()?;
        let deleted = conn
            .execute(
                "DELETE FROM sync_meta WHERE is_deleted = 1 AND hlc_physical_ms < ?1",
                params![cutoff_physical_ms.cast_signed()],
            )
            .map_err(|e| DomainError::StorageFailure(format!("prune_tombstones failed: {e}")))?;
        Ok(deleted)
    }
}

fn row_to_summary(row: &rusqlite::Row<'_>) -> rusqlite::Result<NoteSummary> {
    let id_str: String = row.get(0)?;
    let filename: String = row.get(1)?;
    let title: String = row.get(2)?;
    let body: String = row.get(3)?;
    let tags_json: String = row.get(4)?;
    let done: i32 = row.get(5)?;
    let pinned: i32 = row.get(6)?;
    let created_str: String = row.get(7)?;
    let updated_str: String = row.get(8)?;
    let conflict_str: Option<String> = row.get(9)?;
    let preview: String = row.get(10)?;
    let task_done: i64 = row.get(11)?;
    let task_total: i64 = row.get(12)?;

    let id: NoteId = id_str.parse().map_err(|_| {
        rusqlite::Error::InvalidColumnType(0, "id".to_owned(), rusqlite::types::Type::Text)
    })?;
    let tags: Vec<String> = serde_json::from_str(&tags_json).unwrap_or_default();
    let created_at = DateTime::parse_from_rfc3339(&created_str)
        .map_or_else(|_| Utc::now(), |dt| dt.with_timezone(&Utc));
    let updated_at = DateTime::parse_from_rfc3339(&updated_str)
        .map_or_else(|_| Utc::now(), |dt| dt.with_timezone(&Utc));
    let conflict_of = conflict_str.and_then(|s| s.parse().ok());
    let task_previews = parse_checklist_items(&body).into_iter().take(2).collect();

    Ok(NoteSummary {
        agent_written: row.get(13)?,
        id,
        title,
        filename,
        kind: NoteKind::PublicMd,
        done: done != 0,
        pinned: pinned != 0,
        tags,
        created_at,
        updated_at,
        preview,
        task_done: usize::try_from(task_done).unwrap_or(0),
        task_total: usize::try_from(task_total).unwrap_or(0),
        task_previews,
        color_index: id.orbit_tile_index(),
        conflict_of,
        has_conflict: row.get::<_, i32>(14)? != 0,
    })
}

fn row_to_sync_entry(row: &rusqlite::Row<'_>) -> rusqlite::Result<SyncEntry> {
    let id_str: String = row.get(0)?;
    let kind_str: String = row.get(1)?;
    let filename: String = row.get(2)?;
    let hash_vec: Vec<u8> = row.get(3)?;
    let phys: i64 = row.get(4)?;
    let logical: i64 = row.get(5)?;
    let node_id: i64 = row.get(6)?;
    let is_deleted: i32 = row.get(7)?;
    let base_snapshot: Option<Vec<u8>> = row.get(8)?;

    let id: NoteId = id_str.parse().map_err(|_| {
        rusqlite::Error::InvalidColumnType(0, "id".to_owned(), rusqlite::types::Type::Text)
    })?;
    let kind = match kind_str.as_str() {
        "private_enc" => NoteKind::PrivateEnc,
        "public_attachment" => NoteKind::PublicAttachment,
        "private_attachment" => NoteKind::PrivateAttachment,
        _ => NoteKind::PublicMd,
    };
    let mut content_hash = [0u8; 32];
    if hash_vec.len() == 32 {
        content_hash.copy_from_slice(&hash_vec);
    }

    Ok(SyncEntry {
        id,
        kind,
        filename,
        content_hash,
        hlc: Hlc {
            physical_ms: phys.cast_unsigned(),
            logical: u32::try_from(logical).unwrap_or(0),
            node_id: node_id.cast_unsigned(),
        },
        is_deleted: is_deleted != 0,
        base_snapshot,
    })
}

fn matches_filter(summary: &NoteSummary, filter: &NoteFilter) -> bool {
    if let Some(done) = filter.done
        && summary.done != done
    {
        return false;
    }
    if let Some(pinned) = filter.pinned
        && summary.pinned != pinned
    {
        return false;
    }
    if let Some(tag) = filter.tag.as_deref().filter(|t| !t.is_empty())
        && !summary.tags.iter().any(|t| t == tag)
    {
        return false;
    }
    if let Some(q) = filter
        .query
        .as_deref()
        .map(str::trim)
        .filter(|q| !q.is_empty())
    {
        let needle = q.to_lowercase();
        let hay = format!(
            "{} {} {} {}",
            summary.title,
            summary.preview,
            summary.filename,
            summary.tags.join(" ")
        )
        .to_lowercase();
        if !hay.contains(&needle) {
            return false;
        }
    }
    true
}

fn sort_summaries(items: &mut [NoteSummary], sort: NoteSort) {
    match sort {
        NoteSort::PinnedThenUpdatedDesc => {
            items.sort_by(|a, b| {
                b.pinned
                    .cmp(&a.pinned)
                    .then_with(|| b.updated_at.cmp(&a.updated_at))
                    .then_with(|| a.id.cmp(&b.id))
            });
        }
        NoteSort::UpdatedDesc => {
            items.sort_by(|a, b| {
                b.updated_at
                    .cmp(&a.updated_at)
                    .then_with(|| a.id.cmp(&b.id))
            });
        }
        NoteSort::CreatedDesc => {
            items.sort_by(|a, b| {
                b.created_at
                    .cmp(&a.created_at)
                    .then_with(|| a.id.cmp(&b.id))
            });
        }
        NoteSort::TitleAsc => {
            items.sort_by(|a, b| {
                a.title
                    .to_lowercase()
                    .cmp(&b.title.to_lowercase())
                    .then_with(|| a.id.cmp(&b.id))
            });
        }
    }
}

/// Converts arbitrary user input into a safe FTS5 prefix MATCH expression.
fn build_fts_query(raw: &str) -> Option<String> {
    let mut terms = Vec::new();
    for token in raw.split_whitespace() {
        let cleaned: String = token
            .chars()
            .filter(|c| c.is_alphanumeric() || matches!(c, '_' | '-'))
            .collect();
        if !cleaned.is_empty() {
            let escaped = cleaned.replace('"', "\"\"");
            terms.push(format!("\"{escaped}\"*"));
        }
    }
    if terms.is_empty() {
        None
    } else {
        Some(terms.join(" AND "))
    }
}

fn parse_peer_name_from_conflict_filename(filename: &str) -> Option<String> {
    // Formats:
    // - `<slug> (conflict <peer_name>-<YYYY-MM-DD>-<6hex>).md`
    // - `<slug> (conflict <peer_name>-<YYYY-MM-DD>).md`
    let start = filename.find("(conflict ")? + "(conflict ".len();
    let end = filename[start..].find(')')? + start;
    let inner = &filename[start..end];

    let without_tag = inner
        .rsplit_once('-')
        .filter(|(_, tag)| tag.len() == 6 && tag.bytes().all(|b| b.is_ascii_hexdigit()))
        .map(|(prefix, _)| prefix);

    for candidate in [without_tag, Some(inner)].into_iter().flatten() {
        if let Some((prefix, suffix)) = candidate
            .len()
            .checked_sub(11)
            .filter(|&idx| idx > 0 && candidate.is_char_boundary(idx))
            .map(|idx| candidate.split_at(idx))
            && is_iso_date_suffix(suffix)
        {
            return Some(prefix.to_owned());
        }
    }

    Some(inner.to_owned())
}

fn is_iso_date_suffix(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 11
        && b[0] == b'-'
        && b[5] == b'-'
        && b[8] == b'-'
        && b[1..5].iter().all(u8::is_ascii_digit)
        && b[6..8].iter().all(u8::is_ascii_digit)
        && b[9..11].iter().all(u8::is_ascii_digit)
}

#[cfg(test)]
mod tests {
    use super::parse_peer_name_from_conflict_filename;

    #[test]
    fn parses_peer_name_from_conflict_filenames() {
        assert_eq!(
            parse_peer_name_from_conflict_filename(
                "test2 (conflict aeronote-android-2026-12-15-7a4262).md"
            ),
            Some("aeronote-android".to_owned())
        );
        assert_eq!(
            parse_peer_name_from_conflict_filename("roadmap (conflict Orion-2026-12-13).md"),
            Some("Orion".to_owned())
        );
        assert_eq!(
            parse_peer_name_from_conflict_filename("note (conflict my-device-facade).md"),
            Some("my-device-facade".to_owned())
        );
        assert_eq!(
            parse_peer_name_from_conflict_filename("note (conflict café-2026-12-15-01ab9f).md"),
            Some("café".to_owned())
        );
        assert_eq!(parse_peer_name_from_conflict_filename("plain.md"), None);
    }
}
