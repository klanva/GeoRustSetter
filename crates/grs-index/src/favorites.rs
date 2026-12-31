use grs_core::{FieldPatch, MetadataPatch};
use rusqlite::{params, OptionalExtension, Row};
use serde::{Deserialize, Serialize};

use crate::catalog::CatalogDb;
use crate::error::{IndexError, Result};
use crate::path_util::{haversine_meters, validate_coords};

/// Persisted map favorite location with optional radius and IPTC/XMP location hierarchy.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FavoriteLocation {
    pub id: i64,
    pub name: String,
    pub lat: f64,
    pub lon: f64,
    pub altitude_m: Option<f64>,
    pub radius_m: f64,
    pub sublocation: Option<String>,
    pub city: Option<String>,
    pub state: Option<String>,
    pub country: Option<String>,
    pub country_code: Option<String>,
}

/// Input payload for creating a new map favorite location.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewFavoriteLocation {
    pub name: String,
    pub lat: f64,
    pub lon: f64,
    pub altitude_m: Option<f64>,
    pub radius_m: f64,
    pub sublocation: Option<String>,
    pub city: Option<String>,
    pub state: Option<String>,
    pub country: Option<String>,
    pub country_code: Option<String>,
}

impl FavoriteLocation {
    /// Convert this favorite location into a `MetadataPatch` ready to apply to selected photos.
    pub fn to_metadata_patch(&self) -> MetadataPatch {
        MetadataPatch {
            lat: FieldPatch::Set(self.lat),
            lon: FieldPatch::Set(self.lon),
            altitude_m: match self.altitude_m {
                Some(alt) => FieldPatch::Set(alt),
                None => FieldPatch::Unchanged,
            },
            sublocation: match &self.sublocation {
                Some(v) => FieldPatch::Set(v.clone()),
                None => FieldPatch::Unchanged,
            },
            city: match &self.city {
                Some(v) => FieldPatch::Set(v.clone()),
                None => FieldPatch::Unchanged,
            },
            state: match &self.state {
                Some(v) => FieldPatch::Set(v.clone()),
                None => FieldPatch::Unchanged,
            },
            country: match &self.country {
                Some(v) => FieldPatch::Set(v.clone()),
                None => FieldPatch::Unchanged,
            },
            country_code: match &self.country_code {
                Some(v) => FieldPatch::Set(v.clone()),
                None => FieldPatch::Unchanged,
            },
            ..Default::default()
        }
    }
}

fn validate_favorite_fields(lat: f64, lon: f64, radius_m: f64) -> Result<()> {
    validate_coords(lat, lon)?;
    if !radius_m.is_finite() || radius_m < 0.0 {
        return Err(IndexError::InvalidRadius(radius_m));
    }
    Ok(())
}

fn row_to_favorite(row: &Row<'_>) -> rusqlite::Result<FavoriteLocation> {
    Ok(FavoriteLocation {
        id: row.get(0)?,
        name: row.get(1)?,
        lat: row.get(2)?,
        lon: row.get(3)?,
        altitude_m: row.get(4)?,
        radius_m: row.get(5)?,
        sublocation: row.get(6)?,
        city: row.get(7)?,
        state: row.get(8)?,
        country: row.get(9)?,
        country_code: row.get(10)?,
    })
}

impl CatalogDb {
    /// Insert a new map favorite location and return it with its assigned `id`.
    pub fn create_favorite(&self, fav: &NewFavoriteLocation) -> Result<FavoriteLocation> {
        validate_favorite_fields(fav.lat, fav.lon, fav.radius_m)?;
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(
            "INSERT INTO favorites (
                name, lat, lon, altitude_m, radius_m,
                sublocation, city, state, country, country_code
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
            RETURNING id",
        )?;

        let id: i64 = stmt.query_row(
            params![
                fav.name,
                fav.lat,
                fav.lon,
                fav.altitude_m,
                fav.radius_m,
                fav.sublocation,
                fav.city,
                fav.state,
                fav.country,
                fav.country_code,
            ],
            |row| row.get(0),
        )?;

        Ok(FavoriteLocation {
            id,
            name: fav.name.clone(),
            lat: fav.lat,
            lon: fav.lon,
            altitude_m: fav.altitude_m,
            radius_m: fav.radius_m,
            sublocation: fav.sublocation.clone(),
            city: fav.city.clone(),
            state: fav.state.clone(),
            country: fav.country.clone(),
            country_code: fav.country_code.clone(),
        })
    }

    /// Fetch a map favorite by `id`.
    pub fn get_favorite(&self, id: i64) -> Result<Option<FavoriteLocation>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(
            "SELECT id, name, lat, lon, altitude_m, radius_m,
                    sublocation, city, state, country, country_code
             FROM favorites
             WHERE id = ?1",
        )?;
        Ok(stmt.query_row(params![id], row_to_favorite).optional()?)
    }

    /// List all saved map favorites ordered alphabetically by name.
    pub fn list_favorites(&self) -> Result<Vec<FavoriteLocation>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(
            "SELECT id, name, lat, lon, altitude_m, radius_m,
                    sublocation, city, state, country, country_code
             FROM favorites
             ORDER BY name COLLATE NOCASE ASC, id ASC",
        )?;
        let rows = stmt.query_map([], row_to_favorite)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Update an existing map favorite by `fav.id`. Returns `true` if a row was updated.
    pub fn update_favorite(&self, fav: &FavoriteLocation) -> Result<bool> {
        validate_favorite_fields(fav.lat, fav.lon, fav.radius_m)?;
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(
            "UPDATE favorites
             SET name = ?2, lat = ?3, lon = ?4, altitude_m = ?5, radius_m = ?6,
                 sublocation = ?7, city = ?8, state = ?9, country = ?10, country_code = ?11
             WHERE id = ?1",
        )?;
        let changed = stmt.execute(params![
            fav.id,
            fav.name,
            fav.lat,
            fav.lon,
            fav.altitude_m,
            fav.radius_m,
            fav.sublocation,
            fav.city,
            fav.state,
            fav.country,
            fav.country_code,
        ])?;
        Ok(changed > 0)
    }

    /// Delete a map favorite by `id`. Returns `true` if a row was deleted.
    pub fn delete_favorite(&self, id: i64) -> Result<bool> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached("DELETE FROM favorites WHERE id = ?1")?;
        let changed = stmt.execute(params![id])?;
        Ok(changed > 0)
    }

    /// Find all favorites whose configured `radius_m` covers `(lat, lon)`, sorted by ascending distance.
    pub fn find_matching_favorites(&self, lat: f64, lon: f64) -> Result<Vec<FavoriteLocation>> {
        validate_coords(lat, lon)?;
        let all = self.list_favorites()?;
        let mut matched: Vec<(f64, FavoriteLocation)> = all
            .into_iter()
            .filter_map(|fav| {
                let d = haversine_meters(lat, lon, fav.lat, fav.lon);
                if d <= fav.radius_m {
                    Some((d, fav))
                } else {
                    None
                }
            })
            .collect();
        matched.sort_by(|a, b| a.0.total_cmp(&b.0));
        Ok(matched.into_iter().map(|(_, fav)| fav).collect())
    }
}
