use std::path::PathBuf;

use chrono::Utc;
use grs_core::MetadataPatch;
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::catalog::CatalogDb;
use crate::error::Result;

/// One photo's reversible metadata diff inside an undo batch.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UndoEntry {
    pub path: PathBuf,
    /// Patch that restores the state before the edit (applied on undo).
    pub before: MetadataPatch,
    /// Patch that applies the edit (re-applied on redo).
    pub after: MetadataPatch,
}

/// Persistent atomic batch of metadata edits in the undo/redo stack.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UndoBatch {
    pub id: i64,
    pub label: String,
    pub created_at: String,
    pub entries: Vec<UndoEntry>,
    pub undone: bool,
}

/// Summary of undo/redo stack availability for UI toolbar badges.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct HistoryStatus {
    pub can_undo: bool,
    pub can_redo: bool,
    pub undo_count: usize,
    pub redo_count: usize,
}

fn parse_batch_row(
    id: i64,
    label: String,
    created_at: String,
    entries_json: String,
    undone: i64,
) -> Result<UndoBatch> {
    let entries: Vec<UndoEntry> = serde_json::from_str(&entries_json)?;
    Ok(UndoBatch {
        id,
        label,
        created_at,
        entries,
        undone: undone != 0,
    })
}

impl CatalogDb {
    /// Push a new edit batch onto the persistent undo stack.
    ///
    /// Performs **branching truncation**: any previously undone batches (`undone = 1`) are
    /// atomically deleted in the same transaction before inserting the new active batch.
    pub fn push_undo_batch(&self, label: &str, entries: &[UndoEntry]) -> Result<UndoBatch> {
        let created_at = Utc::now().to_rfc3339();
        let entries_json = serde_json::to_string(entries)?;

        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;

        // Truncate obsolete redo branch so linear history stays consistent.
        tx.execute("DELETE FROM undo_batches WHERE undone = 1", [])?;

        let id: i64 = tx.query_row(
            "INSERT INTO undo_batches (label, created_at, entries_json, undone)
             VALUES (?1, ?2, ?3, 0)
             RETURNING id",
            params![label, created_at, entries_json],
            |row| row.get(0),
        )?;

        tx.commit()?;

        Ok(UndoBatch {
            id,
            label: label.to_owned(),
            created_at,
            entries: entries.to_vec(),
            undone: false,
        })
    }

    pub fn undo_latest(&self) -> Result<Option<UndoBatch>> {
        self.next_history_batch(false, true)
    }

    pub fn redo_latest(&self) -> Result<Option<UndoBatch>> {
        self.next_history_batch(true, true)
    }

    /// Read the candidate without advancing the history until disk writes succeed.
    pub fn peek_history(&self, redo: bool) -> Result<Option<UndoBatch>> {
        self.next_history_batch(redo, false)
    }

    fn next_history_batch(&self, redo: bool, advance: bool) -> Result<Option<UndoBatch>> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        let sql = if redo {
            "SELECT id, label, created_at, entries_json FROM undo_batches WHERE undone = 1 ORDER BY id ASC LIMIT 1"
        } else {
            "SELECT id, label, created_at, entries_json FROM undo_batches WHERE undone = 0 ORDER BY id DESC LIMIT 1"
        };
        let row = tx.query_row(sql, [], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        }).optional()?;
        let Some((id, label, created_at, entries_json)) = row else {
            return Ok(None);
        };
        let mut batch = parse_batch_row(id, label, created_at, entries_json, i64::from(redo))?;
        if advance {
            batch.undone = !redo;
            tx.execute("UPDATE undo_batches SET undone = ?1 WHERE id = ?2", params![batch.undone, id])?;
        }
        tx.commit()?;
        Ok(Some(batch))
    }

    /// Split a partially applied batch so a retry only touches the remaining files.
    pub fn finish_history(&self, batch: &UndoBatch, applied: &[PathBuf]) -> Result<()> {
        if applied.is_empty() {
            return Ok(());
        }
        let paths: std::collections::HashSet<_> = applied.iter().collect();
        let (done, pending): (Vec<_>, Vec<_>) = batch.entries.iter()
            .partition(|entry| paths.contains(&entry.path));
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        let updated = tx.execute(
            "UPDATE undo_batches SET undone = ?1, entries_json = ?2 WHERE id = ?3 AND undone = ?4",
            params![!batch.undone, serde_json::to_string(&done)?, batch.id, batch.undone],
        )?;
        if updated != 1 {
            return Err(rusqlite::Error::QueryReturnedNoRows.into());
        }
        if !pending.is_empty() {
            // Keep the remaining part adjacent to the completed part in stack order.
            let (first, second) = if batch.undone { (done, pending) } else { (pending, done) };
            tx.execute("UPDATE undo_batches SET id = -id WHERE id > ?1", [batch.id])?;
            tx.execute("UPDATE undo_batches SET id = 1-id WHERE id < 0", [])?;
            tx.execute("UPDATE undo_batches SET undone = 0, entries_json = ?1 WHERE id = ?2",
                params![serde_json::to_string(&first)?, batch.id])?;
            tx.execute("INSERT INTO undo_batches (id, label, created_at, entries_json, undone) VALUES (?1, ?2, ?3, ?4, 1)",
                params![batch.id + 1, batch.label, batch.created_at, serde_json::to_string(&second)?])?;
        }
        tx.commit()?;
        Ok(())
    }

    /// List persistent undo/redo batches ordered newest first (`id DESC`).
    pub fn list_history(&self, limit: Option<usize>) -> Result<Vec<UndoBatch>> {
        let conn = self.conn.lock();
        let mut out = Vec::new();
        if let Some(lim) = limit {
            let mut stmt = conn.prepare_cached(
                "SELECT id, label, created_at, entries_json, undone
                 FROM undo_batches
                 ORDER BY id DESC
                 LIMIT ?1",
            )?;
            let mut rows = stmt.query(params![i64::try_from(lim).unwrap_or(i64::MAX)])?;
            while let Some(row) = rows.next()? {
                out.push(parse_batch_row(
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                )?);
            }
        } else {
            let mut stmt = conn.prepare_cached(
                "SELECT id, label, created_at, entries_json, undone
                 FROM undo_batches
                 ORDER BY id DESC",
            )?;
            let mut rows = stmt.query([])?;
            while let Some(row) = rows.next()? {
                out.push(parse_batch_row(
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                )?);
            }
        }
        Ok(out)
    }

    /// Return current undo/redo stack depths for toolbar state.
    pub fn history_status(&self) -> Result<HistoryStatus> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(
            "SELECT
                COALESCE(SUM(CASE WHEN undone = 0 THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN undone = 1 THEN 1 ELSE 0 END), 0)
             FROM undo_batches",
        )?;
        let (undo_count, redo_count) = stmt.query_row([], |row| {
            let u = usize::try_from(row.get::<_, i64>(0)?).unwrap_or(0);
            let r = usize::try_from(row.get::<_, i64>(1)?).unwrap_or(0);
            Ok((u, r))
        })?;
        Ok(HistoryStatus {
            can_undo: undo_count > 0,
            can_redo: redo_count > 0,
            undo_count,
            redo_count,
        })
    }

    /// Clear all persistent undo/redo history rows.
    pub fn clear_history(&self) -> Result<usize> {
        let conn = self.conn.lock();
        let deleted = conn.execute("DELETE FROM undo_batches", [])?;
        Ok(deleted)
    }
}
