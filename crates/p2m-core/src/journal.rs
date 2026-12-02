//! Crash-safe SQLite journal. Only metadata, never message bodies.

use std::path::Path;
use std::sync::{Arc, Mutex};

use rusqlite::{Connection, OptionalExtension, params};

use crate::domain::{ScanResult, SourceItem, TargetRef};
use crate::error::{Error, ErrorCode, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemState {
    Pending,
    Done,
    Verified,
    Skipped,
    Failed,
    Unknown,
}

impl ItemState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Done => "done",
            Self::Verified => "verified",
            Self::Skipped => "skipped",
            Self::Failed => "failed",
            Self::Unknown => "unknown",
        }
    }

    fn parse(s: &str) -> Self {
        match s {
            "done" => Self::Done,
            "verified" => Self::Verified,
            "skipped" => Self::Skipped,
            "failed" => Self::Failed,
            "unknown" => Self::Unknown,
            _ => Self::Pending,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct DeliveryRecord {
    pub target: String,
    pub uid_validity: Option<u32>,
    pub uid: Option<u32>,
    pub etag: Option<String>,
    pub content_sha256: Option<String>,
    pub verified: bool,
}

#[derive(Debug, Clone, Default)]
pub struct RunSummary {
    pub total: usize,
    pub pending: usize,
    pub done: usize,
    pub verified: usize,
    pub skipped: usize,
    pub failed: usize,
    pub unknown: usize,
}

/// Thread-safe journal handle.
#[derive(Clone)]
pub struct Journal {
    conn: Arc<Mutex<Connection>>,
    pub run_id: i64,
}

impl Journal {
    pub fn open(
        path: &Path,
        source_path: &str,
        source_hash: &str,
        target_key: &str,
    ) -> Result<Self> {
        let conn = Self::prepare(path)?;
        conn.execute(
            "INSERT INTO runs (app_version, schema_version, source_path, source_sha256, target_key, started_at)
             VALUES (?1, ?2, ?3, ?4, ?5, datetime('now'))",
            params![env!("CARGO_PKG_VERSION"), 1_i64, source_path, source_hash, target_key],
        )?;
        let run_id = conn.last_insert_rowid();
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            run_id,
        })
    }

    /// Resume the newest unfinished run for the same source, or start one.
    pub fn open_or_resume(
        path: &Path,
        source_path: &str,
        source_hash: &str,
        target_key: &str,
    ) -> Result<Self> {
        let conn = Self::prepare(path)?;
        let existing: Option<i64> = conn
            .query_row(
                "SELECT id FROM runs WHERE source_path = ?1 AND source_sha256 = ?2
                 AND target_key = ?3 AND finished_at IS NULL ORDER BY id DESC LIMIT 1",
                params![source_path, source_hash, target_key],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(run_id) = existing {
            return Ok(Self {
                conn: Arc::new(Mutex::new(conn)),
                run_id,
            });
        }
        conn.execute(
            "INSERT INTO runs (app_version, schema_version, source_path, source_sha256, target_key, started_at)
             VALUES (?1, ?2, ?3, ?4, ?5, datetime('now'))",
            params![env!("CARGO_PKG_VERSION"), 1_i64, source_path, source_hash, target_key],
        )?;
        let run_id = conn.last_insert_rowid();
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            run_id,
        })
    }

    /// Open the newest run for a source without creating one.
    pub fn latest(path: &Path, source_path: &str) -> Result<Option<Self>> {
        if !path.exists() {
            return Ok(None);
        }
        let conn = Self::prepare(path)?;
        let run_id: Option<i64> = conn
            .query_row(
                "SELECT id FROM runs WHERE source_path = ?1 ORDER BY id DESC LIMIT 1",
                params![source_path],
                |row| row.get(0),
            )
            .optional()?;
        Ok(run_id.map(|run_id| Self {
            conn: Arc::new(Mutex::new(conn)),
            run_id,
        }))
    }

    fn prepare(path: &Path) -> Result<Connection> {
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "FULL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.execute_batch(
            r#"
            -- Existing v0.1.0 journals predate the target fingerprint.
            CREATE TABLE IF NOT EXISTS runs (
                id INTEGER PRIMARY KEY,
                app_version TEXT NOT NULL,
                schema_version INTEGER NOT NULL,
                source_path TEXT NOT NULL,
                source_sha256 TEXT NOT NULL,
                target_key TEXT NOT NULL DEFAULT '',
                started_at TEXT NOT NULL,
                finished_at TEXT
            );
            CREATE TABLE IF NOT EXISTS items (
                id INTEGER PRIMARY KEY,
                run_id INTEGER NOT NULL REFERENCES runs(id) ON DELETE CASCADE,
                source_id TEXT NOT NULL,
                folder_path TEXT NOT NULL,
                item_kind TEXT NOT NULL,
                message_class TEXT NOT NULL,
                subject TEXT NOT NULL,
                size_bytes INTEGER NOT NULL,
                target TEXT NOT NULL,
                state TEXT NOT NULL DEFAULT 'pending',
                error_code TEXT,
                error_detail TEXT,
                attempts INTEGER NOT NULL DEFAULT 0,
                updated_at TEXT NOT NULL,
                UNIQUE(run_id, source_id)
            );
            CREATE TABLE IF NOT EXISTS deliveries (
                item_id INTEGER PRIMARY KEY REFERENCES items(id) ON DELETE CASCADE,
                target TEXT NOT NULL,
                uid_validity INTEGER,
                uid INTEGER,
                etag TEXT,
                content_sha256 TEXT,
                verified INTEGER NOT NULL DEFAULT 0,
                delivered_at TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS items_state ON items(run_id, state);
            "#,
        )?;
        let has_target_key: i64 = conn.query_row(
            "SELECT COUNT(*) FROM pragma_table_info('runs') WHERE name = 'target_key'",
            [],
            |row| row.get(0),
        )?;
        if has_target_key == 0 {
            conn.execute(
                "ALTER TABLE runs ADD COLUMN target_key TEXT NOT NULL DEFAULT ''",
                [],
            )?;
        }
        Ok(conn)
    }

    pub fn import_scan(&self, _scan: &ScanResult, plan: &[(SourceItem, TargetRef)]) -> Result<()> {
        let mut conn = self
            .conn
            .lock()
            .map_err(|_| Error::new(ErrorCode::EngJournal, "Journal-Lock vergiftet"))?;
        let tx = conn.transaction()?;
        for (item, target) in plan {
            tx.execute(
                "INSERT OR IGNORE INTO items
                 (run_id, source_id, folder_path, item_kind, message_class, subject, size_bytes, target, state, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'pending', datetime('now'))",
                params![
                    self.run_id,
                    item.source_id,
                    item.folder_path,
                    item.item_kind.as_str(),
                    item.message_class,
                    truncate(&item.subject, 200),
                    item.size_bytes as i64,
                    target.as_str(),
                ],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn state_of(&self, source_id: &str) -> Result<Option<ItemState>> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| Error::new(ErrorCode::EngJournal, "Journal-Lock vergiftet"))?;
        let state: Option<String> = conn
            .query_row(
                "SELECT state FROM items WHERE run_id = ?1 AND source_id = ?2",
                params![self.run_id, source_id],
                |row| row.get(0),
            )
            .optional()?;
        Ok(state.map(|s| ItemState::parse(&s)))
    }

    pub fn set_state(
        &self,
        source_id: &str,
        state: ItemState,
        error_code: Option<&str>,
        error_detail: Option<&str>,
    ) -> Result<()> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| Error::new(ErrorCode::EngJournal, "Journal-Lock vergiftet"))?;
        conn.execute(
            "UPDATE items SET state = ?1, error_code = ?2, error_detail = ?3,
             attempts = attempts + 1, updated_at = datetime('now')
             WHERE run_id = ?4 AND source_id = ?5",
            params![
                state.as_str(),
                error_code,
                error_detail.map(|s| truncate(s, 2000)),
                self.run_id,
                source_id
            ],
        )?;
        Ok(())
    }

    pub fn record_delivery(&self, source_id: &str, delivery: &DeliveryRecord) -> Result<()> {
        let mut conn = self
            .conn
            .lock()
            .map_err(|_| Error::new(ErrorCode::EngJournal, "Journal-Lock vergiftet"))?;
        let tx = conn.transaction()?;
        let item_id: i64 = tx.query_row(
            "SELECT id FROM items WHERE run_id = ?1 AND source_id = ?2",
            params![self.run_id, source_id],
            |row| row.get(0),
        )?;
        tx.execute(
            "INSERT INTO deliveries
             (item_id, target, uid_validity, uid, etag, content_sha256, verified, delivered_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, datetime('now'))
             ON CONFLICT(item_id) DO UPDATE SET
                target = excluded.target, uid_validity = excluded.uid_validity,
                uid = excluded.uid, etag = excluded.etag,
                content_sha256 = excluded.content_sha256, verified = excluded.verified,
                delivered_at = excluded.delivered_at",
            params![
                item_id,
                delivery.target,
                delivery.uid_validity,
                delivery.uid,
                delivery.etag,
                delivery.content_sha256,
                if delivery.verified { 1 } else { 0 },
            ],
        )?;
        tx.execute(
            "UPDATE items SET state = ?1, updated_at = datetime('now')
             WHERE id = ?2",
            params![
                if delivery.verified {
                    "verified"
                } else {
                    "done"
                },
                item_id
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn describe(&self, source_id: &str) -> Result<(ItemState, Option<DeliveryRecord>)> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| Error::new(ErrorCode::EngJournal, "Journal-Lock vergiftet"))?;
        let (state, item_id): (String, i64) = conn.query_row(
            "SELECT state, id FROM items WHERE run_id = ?1 AND source_id = ?2",
            params![self.run_id, source_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let delivery = conn
            .query_row(
                "SELECT target, uid_validity, uid, etag, content_sha256, verified
                 FROM deliveries WHERE item_id = ?1",
                params![item_id],
                |row| {
                    Ok(DeliveryRecord {
                        target: row.get(0)?,
                        uid_validity: row.get(1)?,
                        uid: row.get(2)?,
                        etag: row.get(3)?,
                        content_sha256: row.get(4)?,
                        verified: row.get::<_, i64>(5)? != 0,
                    })
                },
            )
            .optional()?;
        Ok((ItemState::parse(&state), delivery))
    }

    pub fn summary(&self) -> Result<RunSummary> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| Error::new(ErrorCode::EngJournal, "Journal-Lock vergiftet"))?;
        let mut summary = RunSummary::default();
        let mut stmt =
            conn.prepare("SELECT state, COUNT(*) FROM items WHERE run_id = ?1 GROUP BY state")?;
        let rows = stmt.query_map(params![self.run_id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)? as usize))
        })?;
        for row in rows {
            let (state, count) = row?;
            summary.total += count;
            match ItemState::parse(&state) {
                ItemState::Pending => summary.pending += count,
                ItemState::Done => summary.done += count,
                ItemState::Verified => summary.verified += count,
                ItemState::Skipped => summary.skipped += count,
                ItemState::Failed => summary.failed += count,
                ItemState::Unknown => summary.unknown += count,
            }
        }
        Ok(summary)
    }

    pub fn failures(&self) -> Result<Vec<(String, String, String)>> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| Error::new(ErrorCode::EngJournal, "Journal-Lock vergiftet"))?;
        let mut stmt = conn.prepare(
            "SELECT source_id, COALESCE(error_code, ''), COALESCE(error_detail, '')
             FROM items WHERE run_id = ?1 AND state = 'failed' ORDER BY id",
        )?;
        let rows = stmt.query_map(params![self.run_id], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn finish(&self) -> Result<()> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| Error::new(ErrorCode::EngJournal, "Journal-Lock vergiftet"))?;
        conn.execute(
            "UPDATE runs SET finished_at = datetime('now') WHERE id = ?1",
            params![self.run_id],
        )?;
        Ok(())
    }

    pub fn integrity_check(&self) -> Result<()> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| Error::new(ErrorCode::EngJournal, "Journal-Lock vergiftet"))?;
        let result: String = conn.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
        if result != "ok" {
            return Err(Error::new(ErrorCode::EngJournal, result));
        }
        Ok(())
    }
}

fn truncate(value: &str, max: usize) -> String {
    if value.chars().count() <= max {
        value.to_string()
    } else {
        value.chars().take(max).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{ItemKind, ScanResult, SourceItem};

    fn item(id: &str) -> SourceItem {
        SourceItem {
            source_id: id.to_string(),
            entry_id: Vec::new(),
            node_id: 1,
            folder_path: "Posteingang".to_string(),
            item_kind: ItemKind::Mail,
            message_class: "IPM.Note".to_string(),
            subject: "Test".to_string(),
            size_bytes: 1,
            timestamp: None,
            unread: false,
        }
    }

    #[test]
    fn records_states_and_deliveries() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("journal.sqlite3");
        let journal = Journal::open(&path, "test.pst", "hash", "target").unwrap();
        let a = item("a");
        let b = item("b");
        journal
            .import_scan(
                &ScanResult::default(),
                &[
                    (a.clone(), TargetRef::ImapFolder("INBOX".into())),
                    (b.clone(), TargetRef::ImapFolder("INBOX".into())),
                ],
            )
            .unwrap();
        journal
            .set_state("b", ItemState::Failed, Some("IMAP-604"), Some("test"))
            .unwrap();
        journal
            .record_delivery(
                "a",
                &DeliveryRecord {
                    target: "INBOX".into(),
                    uid_validity: Some(1),
                    uid: Some(42),
                    etag: None,
                    content_sha256: Some("abc".into()),
                    verified: true,
                },
            )
            .unwrap();
        let summary = journal.summary().unwrap();
        assert_eq!(summary.total, 2);
        assert_eq!(summary.verified, 1);
        assert_eq!(summary.failed, 1);
        assert_eq!(journal.failures().unwrap().len(), 1);
        assert_eq!(journal.state_of("a").unwrap(), Some(ItemState::Verified));
        journal.integrity_check().unwrap();
    }

    #[test]
    fn resumes_unfinished_run() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("journal.sqlite3");
        let first = Journal::open_or_resume(&path, "test.pst", "hash", "target").unwrap();
        let second = Journal::open_or_resume(&path, "test.pst", "hash", "target").unwrap();
        assert_eq!(first.run_id, second.run_id);
        let other = Journal::open_or_resume(&path, "test.pst", "hash", "other-target").unwrap();
        assert_ne!(first.run_id, other.run_id);
        first.finish().unwrap();
        let third = Journal::open_or_resume(&path, "test.pst", "hash", "target").unwrap();
        assert_ne!(first.run_id, third.run_id);
    }
}
