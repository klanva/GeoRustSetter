use chrono::Utc;
use grs_core::MetadataPatch;
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::catalog::CatalogDb;
use crate::error::Result;

/// Persisted reusable metadata edit template.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MetadataTemplate {
    pub id: i64,
    pub name: String,
    pub patch: MetadataPatch,
    pub updated_at: String,
}

fn parse_template_row(
    id: i64,
    name: String,
    patch_json: String,
    updated_at: String,
) -> Result<MetadataTemplate> {
    let patch: MetadataPatch = serde_json::from_str(&patch_json)?;
    Ok(MetadataTemplate {
        id,
        name,
        patch,
        updated_at,
    })
}

impl CatalogDb {
    /// Create a reusable metadata template and return the stored record.
    pub fn create_template(&self, name: &str, patch: &MetadataPatch) -> Result<MetadataTemplate> {
        let patch_json = serde_json::to_string(patch)?;
        let updated_at = Utc::now().to_rfc3339();
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(
            "INSERT INTO templates (name, patch_json, updated_at)
             VALUES (?1, ?2, ?3)
             RETURNING id",
        )?;
        let id: i64 = stmt.query_row(params![name, patch_json, updated_at], |row| row.get(0))?;
        Ok(MetadataTemplate {
            id,
            name: name.to_owned(),
            patch: patch.clone(),
            updated_at,
        })
    }

    /// Fetch a metadata template by `id`.
    pub fn get_template(&self, id: i64) -> Result<Option<MetadataTemplate>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(
            "SELECT id, name, patch_json, updated_at FROM templates WHERE id = ?1",
        )?;
        let row_opt = stmt
            .query_row(params![id], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                ))
            })
            .optional()?;
        match row_opt {
            Some((id, name, patch_json, updated_at)) => {
                Ok(Some(parse_template_row(id, name, patch_json, updated_at)?))
            }
            None => Ok(None),
        }
    }

    /// Fetch the most recently updated metadata template matching `name` (case-insensitive ASCII).
    pub fn get_template_by_name(&self, name: &str) -> Result<Option<MetadataTemplate>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(
            "SELECT id, name, patch_json, updated_at
             FROM templates
             WHERE name = ?1 COLLATE NOCASE
             ORDER BY id DESC
             LIMIT 1",
        )?;
        let row_opt = stmt
            .query_row(params![name], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                ))
            })
            .optional()?;
        match row_opt {
            Some((id, name, patch_json, updated_at)) => {
                Ok(Some(parse_template_row(id, name, patch_json, updated_at)?))
            }
            None => Ok(None),
        }
    }

    /// List all saved metadata templates ordered most-recently-updated first.
    pub fn list_templates(&self) -> Result<Vec<MetadataTemplate>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(
            "SELECT id, name, patch_json, updated_at
             FROM templates
             ORDER BY updated_at DESC, id DESC",
        )?;
        let mut rows = stmt.query([])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            let id: i64 = row.get(0)?;
            let name: String = row.get(1)?;
            let patch_json: String = row.get(2)?;
            let updated_at: String = row.get(3)?;
            out.push(parse_template_row(id, name, patch_json, updated_at)?);
        }
        Ok(out)
    }

    /// Update an existing template's name and patch, refreshing `updated_at`.
    /// Returns `Ok(None)` if no template with `id` exists.
    pub fn update_template(
        &self,
        id: i64,
        name: &str,
        patch: &MetadataPatch,
    ) -> Result<Option<MetadataTemplate>> {
        let patch_json = serde_json::to_string(patch)?;
        let updated_at = Utc::now().to_rfc3339();
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(
            "UPDATE templates
             SET name = ?2, patch_json = ?3, updated_at = ?4
             WHERE id = ?1",
        )?;
        let changed = stmt.execute(params![id, name, patch_json, updated_at])?;
        if changed == 0 {
            return Ok(None);
        }
        Ok(Some(MetadataTemplate {
            id,
            name: name.to_owned(),
            patch: patch.clone(),
            updated_at,
        }))
    }

    /// Delete a metadata template by `id`. Returns `true` if a row was deleted.
    pub fn delete_template(&self, id: i64) -> Result<bool> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached("DELETE FROM templates WHERE id = ?1")?;
        let changed = stmt.execute(params![id])?;
        Ok(changed > 0)
    }
}
