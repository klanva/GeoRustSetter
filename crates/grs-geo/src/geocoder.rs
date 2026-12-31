//! Sub-microsecond 100% offline reverse geocoder using `kiddo 6.4` `ImmutableKdTree` over 3D ECEF unit vectors.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::num::NonZeroUsize;
use std::path::Path;

use grs_core::{GrsError, GrsResult, LocationInfo};
use kiddo::{ImmutableKdTree, SquaredEuclidean};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use tracing::debug;

use crate::math::{ecef_sq_dist_to_km, lat_lon_to_ecef, validate_lat_lon};

/// Magic header for the compact binary `.grsgeo` cache format.
const CACHE_MAGIC: &[u8; 8] = b"GRSGEO03";
const CACHE_VERSION: u32 = 3;
const MISSING_U16: u16 = u16::MAX;
const MISSING_ELE: i16 = i16::MIN;

/// Language selector for localized place names in offline geocoding and map overlays.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum GeoLang {
    #[default]
    En,
    Ru,
}

/// Zero-allocation borrowed view of a resolved offline reverse-geocoding result.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GeocodedPlaceRef<'a> {
    pub geoname_id: u32,
    pub name: &'a str,
    pub name_ru: Option<&'a str>,
    pub admin1_name: Option<&'a str>,
    pub admin1_name_ru: Option<&'a str>,
    pub country_name: &'a str,
    pub country_name_ru: Option<&'a str>,
    pub country_code: &'a str,
    pub timezone: &'a str,
    pub elevation_m: Option<f64>,
    pub population: u64,
    pub lat: f64,
    pub lon: f64,
    pub distance_km: f64,
}

impl<'a> GeocodedPlaceRef<'a> {
    /// Returns the localized city/place name for `lang`, falling back to `name`.
    pub fn localized_name(&self, lang: GeoLang) -> &'a str {
        match lang {
            GeoLang::Ru => self.name_ru.filter(|s| !s.is_empty()).unwrap_or(self.name),
            GeoLang::En => self.name,
        }
    }

    /// Returns the localized admin1/region name for `lang`, falling back to `admin1_name`.
    pub fn localized_admin1(&self, lang: GeoLang) -> Option<&'a str> {
        match lang {
            GeoLang::Ru => self
                .admin1_name_ru
                .filter(|s| !s.is_empty())
                .or(self.admin1_name),
            GeoLang::En => self.admin1_name,
        }
    }

    /// Returns the localized country name for `lang`, falling back to `country_name`.
    pub fn localized_country(&self, lang: GeoLang) -> &'a str {
        match lang {
            GeoLang::Ru => self
                .country_name_ru
                .filter(|s| !s.is_empty())
                .unwrap_or(self.country_name),
            GeoLang::En => self.country_name,
        }
    }

    /// Converts this borrowed place into a localized `grs_core::LocationInfo`.
    pub fn to_location_info_for_lang(&self, lang: GeoLang) -> LocationInfo {
        LocationInfo {
            sublocation: None,
            city: Some(self.localized_name(lang).to_string()),
            state: self.localized_admin1(lang).map(str::to_string),
            country: Some(self.localized_country(lang).to_string()),
            country_code: Some(self.country_code.to_string()),
        }
    }

    /// Materializes an owned [`GeocodedPlace`].
    pub fn to_owned_place(&self) -> GeocodedPlace {
        GeocodedPlace {
            geoname_id: self.geoname_id,
            name: self.name.to_string(),
            name_ru: self.name_ru.map(str::to_string),
            admin1_name: self.admin1_name.map(str::to_string),
            admin1_name_ru: self.admin1_name_ru.map(str::to_string),
            country_name: self.country_name.to_string(),
            country_name_ru: self.country_name_ru.map(str::to_string),
            country_code: self.country_code.to_string(),
            timezone: self.timezone.to_string(),
            elevation_m: self.elevation_m,
            population: self.population,
            lat: self.lat,
            lon: self.lon,
            distance_km: self.distance_km,
        }
    }
}

/// Resolved offline reverse-geocoding result for a WGS84 coordinate.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GeocodedPlace {
    pub geoname_id: u32,
    pub name: String,
    #[serde(default)]
    pub name_ru: Option<String>,
    pub admin1_name: Option<String>,
    #[serde(default)]
    pub admin1_name_ru: Option<String>,
    pub country_name: String,
    #[serde(default)]
    pub country_name_ru: Option<String>,
    pub country_code: String,
    pub timezone: String,
    pub elevation_m: Option<f64>,
    pub population: u64,
    pub lat: f64,
    pub lon: f64,
    pub distance_km: f64,
}

impl GeocodedPlace {
    /// Returns the localized city/place name for `lang`, falling back to `name`.
    pub fn localized_name(&self, lang: GeoLang) -> &str {
        match lang {
            GeoLang::Ru => self
                .name_ru
                .as_deref()
                .filter(|s| !s.is_empty())
                .unwrap_or(&self.name),
            GeoLang::En => &self.name,
        }
    }

    /// Returns the localized admin1/region name for `lang`, falling back to `admin1_name`.
    pub fn localized_admin1(&self, lang: GeoLang) -> Option<&str> {
        match lang {
            GeoLang::Ru => self
                .admin1_name_ru
                .as_deref()
                .filter(|s| !s.is_empty())
                .or(self.admin1_name.as_deref()),
            GeoLang::En => self.admin1_name.as_deref(),
        }
    }

    /// Returns the localized country name for `lang`, falling back to `country_name`.
    pub fn localized_country(&self, lang: GeoLang) -> &str {
        match lang {
            GeoLang::Ru => self
                .country_name_ru
                .as_deref()
                .filter(|s| !s.is_empty())
                .unwrap_or(&self.country_name),
            GeoLang::En => &self.country_name,
        }
    }

    /// Converts this geocoded place into a `grs_core::LocationInfo` suitable for EXIF/IPTC/XMP tagging (English).
    pub fn to_location_info(&self) -> LocationInfo {
        self.to_location_info_for_lang(GeoLang::En)
    }

    /// Converts this geocoded place into a localized `grs_core::LocationInfo` suitable for EXIF/IPTC/XMP tagging.
    pub fn to_location_info_for_lang(&self, lang: GeoLang) -> LocationInfo {
        LocationInfo {
            sublocation: None,
            city: Some(self.localized_name(lang).to_string()),
            state: self.localized_admin1(lang).map(str::to_string),
            country: Some(self.localized_country(lang).to_string()),
            country_code: Some(self.country_code.clone()),
        }
    }
}

/// Compact fixed-size place record backed by arena string tables for <15 ms cold cache startup.
#[derive(Debug, Clone, Copy)]
struct CompactPlace {
    geoname_id: u32,
    name_off: u32,
    name_len: u16,
    name_ru_off: u32,
    name_ru_len: u16,
    country_idx: u16,
    admin1_idx: u16,
    tz_idx: u16,
    elevation_m: i16,
    population: u64,
    lat: f64,
    lon: f64,
}

/// 100% offline reverse geocoder backed by a 3D unit-sphere ECEF `kiddo::ImmutableKdTree`.
pub struct OfflineGeocoder {
    tree: ImmutableKdTree<f64, 3>,
    places: Vec<CompactPlace>,
    places_by_pop: Vec<u32>,
    ecef_points: Vec<[f64; 3]>,
    names_blob: Vec<u8>,
    names_ru_blob: Vec<u8>,
    countries: Vec<(String, String, String)>, // (ISO2 code, name_en, name_ru)
    admin1s: Vec<(String, String)>,           // (name_en, name_ru)
    timezones: Vec<String>,
}

impl std::fmt::Debug for OfflineGeocoder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OfflineGeocoder")
            .field("places", &self.places.len())
            .field("countries", &self.countries.len())
            .field("admin1s", &self.admin1s.len())
            .field("timezones", &self.timezones.len())
            .finish()
    }
}

impl OfflineGeocoder {
    /// Number of indexed places in the KD-tree.
    pub fn len(&self) -> usize {
        self.places.len()
    }

    /// Returns `true` if no places are indexed.
    pub fn is_empty(&self) -> bool {
        self.places.is_empty()
    }

    /// Loads GeoNames TSV files from `dir` purely into memory (zero disk writes):
    /// - `cities5000.txt` (or falls back to `cities1000.txt` / `cities15000.txt`)
    /// - `admin1CodesASCII.txt` (optional; enriches `admin1_name`)
    /// - `countryInfo.txt` (optional; enriches `country_name`)
    /// - `geonames_ru.tsv` (optional; enriches Russian `name_ru`, `admin1_name_ru`, `country_name_ru`)
    pub fn from_geonames_dir(dir: &Path) -> GrsResult<Self> {
        let cities_path = ["cities5000.txt", "cities1000.txt", "cities15000.txt"]
            .iter()
            .map(|f| dir.join(f))
            .find(|p| p.is_file())
            .ok_or_else(|| GrsError::Io {
                path: dir.join("cities5000.txt").display().to_string(),
                source: std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "GeoNames cities file (cities5000.txt) not found",
                ),
            })?;

        let admin1_path = dir.join("admin1CodesASCII.txt");
        let country_path = dir.join("countryInfo.txt");
        let ru_path = dir.join("geonames_ru.tsv");
        Self::from_geonames_files_with_ru(
            &cities_path,
            admin1_path.is_file().then_some(admin1_path.as_path()),
            country_path.is_file().then_some(country_path.as_path()),
            ru_path.is_file().then_some(ru_path.as_path()),
        )
    }

    /// Parses explicit GeoNames TSV file paths into an [`OfflineGeocoder`] without Russian names.
    pub fn from_geonames_files(
        cities_path: &Path,
        admin1_path: Option<&Path>,
        country_info_path: Option<&Path>,
    ) -> GrsResult<Self> {
        Self::from_geonames_files_with_ru(cities_path, admin1_path, country_info_path, None)
    }

    /// Parses explicit GeoNames TSV file paths (including optional `geonames_ru.tsv`) into an [`OfflineGeocoder`].
    pub fn from_geonames_files_with_ru(
        cities_path: &Path,
        admin1_path: Option<&Path>,
        country_info_path: Option<&Path>,
        ru_names_path: Option<&Path>,
    ) -> GrsResult<Self> {
        // 0. Parse optional geonames_ru.tsv -> geoname_id -> Russian name
        let mut ru_names: HashMap<u32, String> = HashMap::new();
        if let Some(rp) = ru_names_path {
            let file = File::open(rp).map_err(|source| GrsError::Io {
                path: rp.display().to_string(),
                source,
            })?;
            for line in BufReader::new(file).lines() {
                let line = line.map_err(|source| GrsError::Io {
                    path: rp.display().to_string(),
                    source,
                })?;
                if line.is_empty() || line.starts_with('#') {
                    continue;
                }
                let Some((id_s, ru_s)) = line.split_once('\t') else {
                    continue;
                };
                let Ok(gid) = id_s.trim().parse::<u32>() else {
                    continue;
                };
                let ru_trimmed = ru_s.trim();
                if !ru_trimmed.is_empty() {
                    ru_names.entry(gid).or_insert_with(|| ru_trimmed.to_string());
                }
            }
        }

        // 1. Parse countryInfo.txt -> ISO2 -> (ISO2, name_en, name_ru)
        let mut country_map: HashMap<String, u16> = HashMap::with_capacity(260);
        let mut countries: Vec<(String, String, String)> = Vec::with_capacity(260);
        if let Some(cp) = country_info_path {
            let file = File::open(cp).map_err(|source| GrsError::Io {
                path: cp.display().to_string(),
                source,
            })?;
            for line in BufReader::new(file).lines() {
                let line = line.map_err(|source| GrsError::Io {
                    path: cp.display().to_string(),
                    source,
                })?;
                if line.is_empty() || line.starts_with('#') {
                    continue;
                }
                let cols: Vec<&str> = line.split('\t').collect();
                if cols.len() <= 4 {
                    continue;
                }
                let code = cols[0].trim();
                let country_name = cols[4].trim();
                let country_ru = cols
                    .get(16)
                    .and_then(|s| s.trim().parse::<u32>().ok())
                    .and_then(|gid| ru_names.get(&gid))
                    .cloned()
                    .unwrap_or_default();
                if !code.is_empty()
                    && !country_map.contains_key(code)
                    && countries.len() < u16::MAX as usize
                {
                    let idx = countries.len() as u16;
                    country_map.insert(code.to_string(), idx);
                    countries.push((code.to_string(), country_name.to_string(), country_ru));
                }
            }
        }

        // 2. Parse admin1CodesASCII.txt -> "CC.ADMIN1" -> admin1 index
        let mut admin1_map: HashMap<String, u16> = HashMap::with_capacity(4096);
        let mut admin1s: Vec<(String, String)> = Vec::with_capacity(4096);
        if let Some(ap) = admin1_path {
            let file = File::open(ap).map_err(|source| GrsError::Io {
                path: ap.display().to_string(),
                source,
            })?;
            for line in BufReader::new(file).lines() {
                let line = line.map_err(|source| GrsError::Io {
                    path: ap.display().to_string(),
                    source,
                })?;
                if line.is_empty() || line.starts_with('#') {
                    continue;
                }
                let mut cols = line.split('\t');
                let Some(key) = cols.next().map(str::trim) else {
                    continue;
                };
                let utf8_name = cols.next().map(str::trim).unwrap_or("");
                let ascii_name = cols.next().map(str::trim).unwrap_or("");
                let admin1_ru = cols
                    .next()
                    .and_then(|s| s.trim().parse::<u32>().ok())
                    .and_then(|gid| ru_names.get(&gid))
                    .cloned()
                    .unwrap_or_default();
                let chosen = if !utf8_name.is_empty() {
                    utf8_name
                } else {
                    ascii_name
                };
                if !key.is_empty()
                    && !chosen.is_empty()
                    && !admin1_map.contains_key(key)
                    && admin1s.len() < u16::MAX as usize
                {
                    let idx = admin1s.len() as u16;
                    admin1_map.insert(key.to_string(), idx);
                    admin1s.push((chosen.to_string(), admin1_ru));
                }
            }
        }

        // 3. Parse cities5000.txt (19 tab-separated columns)
        let raw_cities = fs::read_to_string(cities_path).map_err(|source| GrsError::Io {
            path: cities_path.display().to_string(),
            source,
        })?;

        let mut places: Vec<CompactPlace> = Vec::with_capacity(72_000);
        let mut names_blob: Vec<u8> = Vec::with_capacity(1_200_000);
        let mut names_ru_blob: Vec<u8> = Vec::with_capacity(700_000);
        let mut tz_map: HashMap<String, u16> = HashMap::with_capacity(512);
        let mut timezones: Vec<String> = Vec::with_capacity(512);
        let mut ecef_points: Vec<[f64; 3]> = Vec::with_capacity(72_000);
        let mut admin_key_buf = String::with_capacity(32);

        for line in raw_cities.lines() {
            if line.is_empty() {
                continue;
            }
            let mut cols = line.split('\t');
            let Some(id_s) = cols.next() else { continue };
            let Some(name_s) = cols.next() else { continue };
            let _ascii = cols.next();
            let _alt = cols.next();
            let Some(lat_s) = cols.next() else { continue };
            let Some(lon_s) = cols.next() else { continue };
            let _fclass = cols.next();
            let _fcode = cols.next();
            let Some(cc_s) = cols.next() else { continue };
            let _cc2 = cols.next();
            let admin1_code = cols.next().unwrap_or("");
            let _a2 = cols.next();
            let _a3 = cols.next();
            let _a4 = cols.next();
            let pop_s = cols.next().unwrap_or("0");
            let ele_s = cols.next().unwrap_or("");
            let dem_s = cols.next().unwrap_or("");
            let tz_s = cols.next().unwrap_or("");

            let Ok(geoname_id) = id_s.parse::<u32>() else {
                continue;
            };
            let Ok(lat) = lat_s.parse::<f64>() else {
                continue;
            };
            let Ok(lon) = lon_s.parse::<f64>() else {
                continue;
            };
            if !validate_lat_lon(lat, lon) {
                continue;
            }

            let country_idx = if let Some(&idx) = country_map.get(cc_s) {
                idx
            } else if countries.len() < u16::MAX as usize {
                let idx = countries.len() as u16;
                country_map.insert(cc_s.to_string(), idx);
                countries.push((cc_s.to_string(), cc_s.to_string(), String::new()));
                idx
            } else {
                MISSING_U16
            };

            let admin1_idx = if !admin1_code.is_empty() {
                admin_key_buf.clear();
                admin_key_buf.push_str(cc_s);
                admin_key_buf.push('.');
                admin_key_buf.push_str(admin1_code);
                admin1_map.get(&admin_key_buf).copied().unwrap_or(MISSING_U16)
            } else {
                MISSING_U16
            };

            let tz_idx = if tz_s.is_empty() {
                MISSING_U16
            } else if let Some(&idx) = tz_map.get(tz_s) {
                idx
            } else if timezones.len() < u16::MAX as usize {
                let idx = timezones.len() as u16;
                tz_map.insert(tz_s.to_string(), idx);
                timezones.push(tz_s.to_string());
                idx
            } else {
                MISSING_U16
            };

            let population = pop_s.parse::<u64>().unwrap_or(0);
            let elevation_m = parse_geonames_ele(ele_s)
                .or_else(|| parse_geonames_ele(dem_s))
                .unwrap_or(MISSING_ELE);

            let name_bytes = name_s.as_bytes();
            let name_len = name_bytes.len().min(u16::MAX as usize) as u16;
            let name_off = names_blob.len() as u32;
            names_blob.extend_from_slice(&name_bytes[..usize::from(name_len)]);

            let (name_ru_off, name_ru_len) = if let Some(ru_name) = ru_names.get(&geoname_id) {
                let rb = ru_name.as_bytes();
                let rl = rb.len().min(u16::MAX as usize) as u16;
                let ro = names_ru_blob.len() as u32;
                names_ru_blob.extend_from_slice(&rb[..usize::from(rl)]);
                (ro, rl)
            } else {
                (0, 0)
            };

            places.push(CompactPlace {
                geoname_id,
                name_off,
                name_len,
                name_ru_off,
                name_ru_len,
                country_idx,
                admin1_idx,
                tz_idx,
                elevation_m,
                population,
                lat,
                lon,
            });
            ecef_points.push(lat_lon_to_ecef(lat, lon));
        }

        let places_by_pop = build_places_by_pop(&places);
        Self::from_parts(
            places,
            places_by_pop,
            names_blob,
            names_ru_blob,
            countries,
            admin1s,
            timezones,
            ecef_points,
        )
    }

    /// Loads from binary cache if it exists and is at least as new as the source GeoNames files
    /// (`cities5000.txt`, `geonames_ru.tsv`, `admin1CodesASCII.txt`, `countryInfo.txt`),
    /// otherwise parses GeoNames TSVs and writes the binary cache for future <15 ms cold loads.
    pub fn load_or_build_cache(geonames_dir: &Path, cache_path: &Path) -> GrsResult<Self> {
        if cache_path.is_file() {
            let cache_fresh = is_cache_fresh(
                cache_path,
                &[
                    geonames_dir.join("cities5000.txt"),
                    geonames_dir.join("cities1000.txt"),
                    geonames_dir.join("cities15000.txt"),
                    geonames_dir.join("geonames_ru.tsv"),
                    geonames_dir.join("admin1CodesASCII.txt"),
                    geonames_dir.join("countryInfo.txt"),
                ],
            );
            if cache_fresh {
                if let Ok(loaded) = Self::load_cache(cache_path) {
                    return Ok(loaded);
                }
            }
        }

        let built = Self::from_geonames_dir(geonames_dir)?;
        if let Some(parent) = cache_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let _ = built.save_cache(cache_path);
        Ok(built)
    }

    /// Saves the indexed geocoder into a compact `.grsgeo` (`GRSGEO03`) binary cache file.
    pub fn save_cache(&self, path: &Path) -> GrsResult<()> {
        let tmp_path = path.with_extension("grsgeo.tmp");
        let file = File::create(&tmp_path).map_err(|source| GrsError::Io {
            path: tmp_path.display().to_string(),
            source,
        })?;
        let mut w = BufWriter::with_capacity(256 * 1024, file);

        let write_err = |source: std::io::Error| GrsError::Io {
            path: tmp_path.display().to_string(),
            source,
        };

        w.write_all(CACHE_MAGIC).map_err(write_err)?;
        w.write_all(&CACHE_VERSION.to_le_bytes()).map_err(write_err)?;
        w.write_all(&(self.places.len() as u32).to_le_bytes())
            .map_err(write_err)?;
        w.write_all(&(self.countries.len() as u32).to_le_bytes())
            .map_err(write_err)?;
        w.write_all(&(self.admin1s.len() as u32).to_le_bytes())
            .map_err(write_err)?;
        w.write_all(&(self.timezones.len() as u32).to_le_bytes())
            .map_err(write_err)?;
        w.write_all(&(self.names_blob.len() as u32).to_le_bytes())
            .map_err(write_err)?;
        w.write_all(&(self.names_ru_blob.len() as u32).to_le_bytes())
            .map_err(write_err)?;

        for (code, name_en, name_ru) in &self.countries {
            write_str_u16(&mut w, code).map_err(write_err)?;
            write_str_u16(&mut w, name_en).map_err(write_err)?;
            write_str_u16(&mut w, name_ru).map_err(write_err)?;
        }
        for (name_en, name_ru) in &self.admin1s {
            write_str_u16(&mut w, name_en).map_err(write_err)?;
            write_str_u16(&mut w, name_ru).map_err(write_err)?;
        }
        for tz in &self.timezones {
            write_str_u16(&mut w, tz).map_err(write_err)?;
        }
        w.write_all(&self.names_blob).map_err(write_err)?;
        w.write_all(&self.names_ru_blob).map_err(write_err)?;

        for p in &self.places {
            w.write_all(&p.geoname_id.to_le_bytes()).map_err(write_err)?;
            w.write_all(&p.name_off.to_le_bytes()).map_err(write_err)?;
            w.write_all(&p.name_len.to_le_bytes()).map_err(write_err)?;
            w.write_all(&p.name_ru_off.to_le_bytes()).map_err(write_err)?;
            w.write_all(&p.name_ru_len.to_le_bytes()).map_err(write_err)?;
            w.write_all(&p.country_idx.to_le_bytes()).map_err(write_err)?;
            w.write_all(&p.admin1_idx.to_le_bytes()).map_err(write_err)?;
            w.write_all(&p.tz_idx.to_le_bytes()).map_err(write_err)?;
            w.write_all(&p.elevation_m.to_le_bytes()).map_err(write_err)?;
            w.write_all(&p.population.to_le_bytes()).map_err(write_err)?;
            w.write_all(&p.lat.to_le_bytes()).map_err(write_err)?;
            w.write_all(&p.lon.to_le_bytes()).map_err(write_err)?;
        }

        // Persist precomputed 3D ECEF unit vectors so cold cache load skips 70k+ sin/cos calls.
        for pt in &self.ecef_points {
            w.write_all(&pt[0].to_le_bytes()).map_err(write_err)?;
            w.write_all(&pt[1].to_le_bytes()).map_err(write_err)?;
            w.write_all(&pt[2].to_le_bytes()).map_err(write_err)?;
        }

        for &idx in &self.places_by_pop {
            w.write_all(&idx.to_le_bytes()).map_err(write_err)?;
        }

        w.flush().map_err(write_err)?;
        drop(w);

        if path.exists() {
            let _ = fs::remove_file(path);
        }
        fs::rename(&tmp_path, path).map_err(|source| GrsError::Io {
            path: path.display().to_string(),
            source,
        })?;
        Ok(())
    }

    /// Loads an [`OfflineGeocoder`] from a compact `.grsgeo` (`GRSGEO03`) binary cache file (<15 ms for 70k cities).
    pub fn load_cache(path: &Path) -> GrsResult<Self> {
        let bytes = fs::read(path).map_err(|source| GrsError::Io {
            path: path.display().to_string(),
            source,
        })?;
        let pstr = path.display().to_string();
        let mut cur = ByteCursor::new(&bytes, &pstr);

        let magic = cur.read_bytes(8)?;
        if magic != CACHE_MAGIC {
            return Err(GrsError::MalformedMetadata {
                path: pstr,
                reason: "Invalid .grsgeo magic header".to_string(),
            });
        }
        let version = cur.read_u32()?;
        if version != CACHE_VERSION {
            return Err(GrsError::MalformedMetadata {
                path: pstr,
                reason: format!("Unsupported .grsgeo version: {version}"),
            });
        }

        let num_places = cur.read_u32()? as usize;
        let num_countries = cur.read_u32()? as usize;
        let num_admin1 = cur.read_u32()? as usize;
        let num_tz = cur.read_u32()? as usize;
        let blob_len = cur.read_u32()? as usize;
        let ru_blob_len = cur.read_u32()? as usize;

        let mut countries = Vec::with_capacity(num_countries);
        for _ in 0..num_countries {
            let code = cur.read_str_u16()?;
            let name_en = cur.read_str_u16()?;
            let name_ru = cur.read_str_u16()?;
            countries.push((code, name_en, name_ru));
        }

        let mut admin1s = Vec::with_capacity(num_admin1);
        for _ in 0..num_admin1 {
            let name_en = cur.read_str_u16()?;
            let name_ru = cur.read_str_u16()?;
            admin1s.push((name_en, name_ru));
        }

        let mut timezones = Vec::with_capacity(num_tz);
        for _ in 0..num_tz {
            timezones.push(cur.read_str_u16()?);
        }

        let names_blob = cur.read_bytes(blob_len)?.to_vec();
        let names_ru_blob = cur.read_bytes(ru_blob_len)?.to_vec();

        const RECORD_BYTES: usize = 4 + 4 + 2 + 4 + 2 + 2 + 2 + 2 + 2 + 8 + 8 + 8; // 48 bytes
        const ECEF_BYTES: usize = 24; // 3 * f64
        const POP_IDX_BYTES: usize = 4; // u32
        let records_raw = cur.read_bytes(num_places.saturating_mul(RECORD_BYTES))?;
        let ecef_raw = cur.read_bytes(num_places.saturating_mul(ECEF_BYTES))?;
        let pop_raw = cur.read_bytes(num_places.saturating_mul(POP_IDX_BYTES))?;
        let (chunks, _) = records_raw.as_chunks::<RECORD_BYTES>();
        let (ecef_chunks, _) = ecef_raw.as_chunks::<ECEF_BYTES>();
        let (pop_chunks, _) = pop_raw.as_chunks::<POP_IDX_BYTES>();

        let blob_len_total = names_blob.len();
        let ru_blob_len_total = names_ru_blob.len();
        let (places_res, (ecef_points, pop_res)) = rayon::join(
            || {
                let mut places = Vec::with_capacity(num_places);
                for chunk in chunks {
                    let geoname_id = u32::from_le_bytes(chunk[0..4].try_into().unwrap());
                    let name_off = u32::from_le_bytes(chunk[4..8].try_into().unwrap());
                    let name_len = u16::from_le_bytes(chunk[8..10].try_into().unwrap());
                    let name_ru_off = u32::from_le_bytes(chunk[10..14].try_into().unwrap());
                    let name_ru_len = u16::from_le_bytes(chunk[14..16].try_into().unwrap());
                    let country_idx = u16::from_le_bytes(chunk[16..18].try_into().unwrap());
                    let admin1_idx = u16::from_le_bytes(chunk[18..20].try_into().unwrap());
                    let tz_idx = u16::from_le_bytes(chunk[20..22].try_into().unwrap());
                    let elevation_m = i16::from_le_bytes(chunk[22..24].try_into().unwrap());
                    let population = u64::from_le_bytes(chunk[24..32].try_into().unwrap());
                    let lat = f64::from_le_bytes(chunk[32..40].try_into().unwrap());
                    let lon = f64::from_le_bytes(chunk[40..48].try_into().unwrap());

                    if (name_off as usize).saturating_add(usize::from(name_len)) > blob_len_total {
                        return Err(());
                    }
                    if name_ru_len > 0
                        && (name_ru_off as usize).saturating_add(usize::from(name_ru_len))
                            > ru_blob_len_total
                    {
                        return Err(());
                    }

                    places.push(CompactPlace {
                        geoname_id,
                        name_off,
                        name_len,
                        name_ru_off,
                        name_ru_len,
                        country_idx,
                        admin1_idx,
                        tz_idx,
                        elevation_m,
                        population,
                        lat,
                        lon,
                    });
                }
                Ok(places)
            },
            || {
                let mut pts = Vec::with_capacity(num_places);
                for c in ecef_chunks {
                    pts.push([
                        f64::from_le_bytes(c[0..8].try_into().unwrap()),
                        f64::from_le_bytes(c[8..16].try_into().unwrap()),
                        f64::from_le_bytes(c[16..24].try_into().unwrap()),
                    ]);
                }
                let mut pop_idx = Vec::with_capacity(num_places);
                for c in pop_chunks {
                    let idx = u32::from_le_bytes(*c);
                    if (idx as usize) >= num_places {
                        return (pts, Err(()));
                    }
                    pop_idx.push(idx);
                }
                (pts, Ok(pop_idx))
            },
        );

        let places = places_res.map_err(|()| GrsError::MalformedMetadata {
            path: pstr.clone(),
            reason: "Corrupted place name offset in .grsgeo".to_string(),
        })?;
        let places_by_pop = pop_res.map_err(|()| GrsError::MalformedMetadata {
            path: pstr,
            reason: "Corrupted population index in .grsgeo".to_string(),
        })?;

        Self::from_parts(
            places,
            places_by_pop,
            names_blob,
            names_ru_blob,
            countries,
            admin1s,
            timezones,
            ecef_points,
        )
    }

    /// Creates a lightweight built-in fallback geocoder containing major world capitals and hubs
    /// (with Russian names and Sharm El Sheikh) when external `data/geonames` files are absent.
    pub fn builtin_fallback() -> Self {
        #[allow(clippy::type_complexity)]
        const BUILTIN_CITIES: &[(
            u32,
            &str,
            &str,
            &str,
            &str,
            &str,
            &str,
            &str,
            &str,
            i16,
            u64,
            f64,
            f64,
        )] = &[
            (524901, "Moscow", "Москва", "Moscow", "Москва", "Russia", "Россия", "RU", "Europe/Moscow", 144, 13_010_112, 55.7522, 37.6156),
            (498817, "Saint Petersburg", "Санкт-Петербург", "St.-Petersburg", "Санкт-Петербург", "Russia", "Россия", "RU", "Europe/Moscow", 12, 5_601_911, 59.9386, 30.3141),
            (2643743, "London", "Лондон", "England", "Англия", "United Kingdom", "Великобритания", "GB", "Europe/London", 25, 8_961_989, 51.5085, -0.1257),
            (2988507, "Paris", "Париж", "Ile-de-France", "Иль-де-Франс", "France", "Франция", "FR", "Europe/Paris", 42, 2_138_551, 48.8534, 2.3488),
            (2950159, "Berlin", "Берлин", "State of Berlin", "Берлин", "Germany", "Германия", "DE", "Europe/Berlin", 43, 3_426_354, 52.5244, 13.4105),
            (3169070, "Rome", "Рим", "Lazio", "Лацио", "Italy", "Италия", "IT", "Europe/Rome", 37, 2_318_895, 41.8919, 12.5113),
            (3117735, "Madrid", "Мадрид", "Madrid", "Мадрид", "Spain", "Испания", "ES", "Europe/Madrid", 657, 3_255_944, 40.4165, -3.7026),
            (2759794, "Amsterdam", "Амстердам", "North Holland", "Северная Голландия", "Netherlands", "Нидерланды", "NL", "Europe/Amsterdam", 2, 741_636, 52.3740, 4.8897),
            (2657896, "Zurich", "Цюрих", "Zurich", "Цюрих", "Switzerland", "Швейцария", "CH", "Europe/Zurich", 408, 341_730, 47.3667, 8.5500),
            (2761369, "Vienna", "Вена", "Vienna", "Вена", "Austria", "Австрия", "AT", "Europe/Vienna", 171, 1_691_468, 48.2085, 16.3721),
            (3067696, "Prague", "Прага", "Prague", "Прага", "Czechia", "Чехия", "CZ", "Europe/Prague", 235, 1_165_581, 50.0880, 14.4208),
            (756135, "Warsaw", "Варшава", "Masovia", "Мазовецкое воеводство", "Poland", "Польша", "PL", "Europe/Warsaw", 113, 1_702_139, 52.2298, 21.0118),
            (2673730, "Stockholm", "Стокгольм", "Stockholm", "Стокгольм", "Sweden", "Швеция", "SE", "Europe/Stockholm", 28, 1_515_017, 59.3326, 18.0649),
            (3413829, "Reykjavik", "Рейкьявик", "Capital Region", "Столичный регион", "Iceland", "Исландия", "IS", "Atlantic/Reykjavik", 15, 118_918, 64.1355, -21.8954),
            (745044, "Istanbul", "Стамбул", "Istanbul", "Стамбул", "Turkey", "Турция", "TR", "Europe/Istanbul", 40, 14_804_116, 41.0138, 28.9497),
            (5128581, "New York City", "Нью-Йорк", "New York", "Нью-Йорк", "United States", "США", "US", "America/New_York", 10, 8_804_190, 40.7143, -74.0060),
            (5368361, "Los Angeles", "Лос-Анджелес", "California", "Калифорния", "United States", "США", "US", "America/Los_Angeles", 89, 3_898_747, 34.0522, -118.2437),
            (5391959, "San Francisco", "Сан-Франциско", "California", "Калифорния", "United States", "США", "US", "America/Los_Angeles", 16, 873_965, 37.7749, -122.4194),
            (4887398, "Chicago", "Чикаго", "Illinois", "Иллинойс", "United States", "США", "US", "America/Chicago", 181, 2_746_388, 41.8500, -87.6501),
            (5809844, "Seattle", "Сиэтл", "Washington", "Вашингтон", "United States", "США", "US", "America/Los_Angeles", 56, 737_015, 47.6062, -122.3321),
            (5879400, "Anchorage", "Анкоридж", "Alaska", "Аляска", "United States", "США", "US", "America/Anchorage", 31, 291_247, 61.2181, -149.9003),
            (5856195, "Honolulu", "Гонолулу", "Hawaii", "Гавайи", "United States", "США", "US", "Pacific/Honolulu", 6, 350_964, 21.3069, -157.8583),
            (6167865, "Toronto", "Торонто", "Ontario", "Онтарио", "Canada", "Канада", "CA", "America/Toronto", 76, 2_600_000, 43.7001, -79.4163),
            (6173331, "Vancouver", "Ванкувер", "British Columbia", "Британская Колумбия", "Canada", "Канада", "CA", "America/Vancouver", 2, 600_000, 49.2497, -123.1193),
            (3530597, "Mexico City", "Мехико", "Mexico City", "Мехико", "Mexico", "Мексика", "MX", "America/Mexico_City", 2240, 12_294_193, 19.4285, -99.1277),
            (3448439, "Sao Paulo", "Сан-Паулу", "Sao Paulo", "Сан-Паулу", "Brazil", "Бразилия", "BR", "America/Sao_Paulo", 769, 10_021_295, -23.5475, -46.6361),
            (3435910, "Buenos Aires", "Буэнос-Айрес", "Buenos Aires F.D.", "Буэнос-Айрес", "Argentina", "Аргентина", "AR", "America/Argentina/Buenos_Aires", 25, 13_076_300, -34.6132, -58.3772),
            (3871336, "Santiago", "Сантьяго", "Santiago Metropolitan", "Сантьяго", "Chile", "Чили", "CL", "America/Santiago", 570, 4_837_295, -33.4569, -70.6483),
            (1850147, "Tokyo", "Токио", "Tokyo", "Токио", "Japan", "Япония", "JP", "Asia/Tokyo", 44, 9_733_276, 35.6895, 139.6917),
            (1853909, "Osaka", "Осака", "Osaka", "Осака", "Japan", "Япония", "JP", "Asia/Tokyo", 20, 2_753_862, 34.6937, 135.5022),
            (1835848, "Seoul", "Сеул", "Seoul", "Сеул", "South Korea", "Южная Корея", "KR", "Asia/Seoul", 38, 10_349_312, 37.5660, 126.9784),
            (1816670, "Beijing", "Пекин", "Beijing", "Пекин", "China", "Китай", "CN", "Asia/Shanghai", 49, 18_960_744, 39.9075, 116.3972),
            (1796236, "Shanghai", "Шанхай", "Shanghai", "Шанхай", "China", "Китай", "CN", "Asia/Shanghai", 12, 22_315_474, 31.2222, 121.4581),
            (1819729, "Hong Kong", "Гонконг", "Central and Western", "Гонконг", "Hong Kong", "Гонконг", "HK", "Asia/Hong_Kong", 32, 7_482_500, 22.2783, 114.1747),
            (1880252, "Singapore", "Сингапур", "Central Singapore", "Центральный Сингапур", "Singapore", "Сингапур", "SG", "Asia/Singapore", 15, 5_638_700, 1.2897, 103.8501),
            (1609350, "Bangkok", "Бангкок", "Bangkok", "Бангкок", "Thailand", "Таиланд", "TH", "Asia/Bangkok", 5, 5_104_476, 13.7540, 100.5014),
            (1275339, "Mumbai", "Мумбаи", "Maharashtra", "Махараштра", "India", "Индия", "IN", "Asia/Kolkata", 14, 12_691_836, 19.0728, 72.8826),
            (1273294, "Delhi", "Дели", "Delhi", "Дели", "India", "Индия", "IN", "Asia/Kolkata", 227, 10_927_986, 28.6519, 77.2315),
            (292223, "Dubai", "Дубай", "Dubai", "Дубай", "United Arab Emirates", "ОАЭ", "AE", "Asia/Dubai", 5, 2_956_587, 25.0772, 55.3093),
            (360630, "Cairo", "Каир", "Cairo", "Каир", "Egypt", "Египет", "EG", "Africa/Cairo", 23, 9_606_916, 30.0626, 31.2497),
            (349340, "Sharm el-Sheikh", "Шарм-эль-Шейх", "South Sinai", "Южный Синай", "Egypt", "Египет", "EG", "Africa/Cairo", 11, 38_478, 27.9158, 34.3299),
            (993800, "Johannesburg", "Йоханнесбург", "Gauteng", "Гаутенг", "South Africa", "ЮАР", "ZA", "Africa/Johannesburg", 1753, 2_026_469, -26.2023, 28.0436),
            (184745, "Nairobi", "Найроби", "Nairobi Area", "Найроби", "Kenya", "Кения", "KE", "Africa/Nairobi", 1661, 4_397_073, -1.2833, 36.8167),
            (2147714, "Sydney", "Сидней", "New South Wales", "Новый Южный Уэльс", "Australia", "Австралия", "AU", "Australia/Sydney", 19, 4_627_345, -33.8678, 151.2073),
            (2158177, "Melbourne", "Мельбурн", "Victoria", "Виктория", "Australia", "Австралия", "AU", "Australia/Melbourne", 31, 4_246_375, -37.8140, 144.9633),
            (2193733, "Auckland", "Окленд", "Auckland", "Окленд", "New Zealand", "Новая Зеландия", "NZ", "Pacific/Auckland", 26, 1_346_091, -36.8485, 174.7633),
        ];

        let mut places = Vec::with_capacity(BUILTIN_CITIES.len());
        let mut names_blob = Vec::with_capacity(1024);
        let mut names_ru_blob = Vec::with_capacity(1024);
        let mut countries = Vec::new();
        let mut admin1s = Vec::new();
        let mut timezones = Vec::new();
        let mut ecef_points = Vec::with_capacity(BUILTIN_CITIES.len());

        let mut country_map: HashMap<&str, u16> = HashMap::new();
        let mut admin1_map: HashMap<&str, u16> = HashMap::new();
        let mut tz_map: HashMap<&str, u16> = HashMap::new();

        for &(id, name, name_ru, admin1, admin1_ru, country, country_ru, cc, tz, ele, pop, lat, lon) in
            BUILTIN_CITIES
        {
            let country_idx = *country_map.entry(cc).or_insert_with(|| {
                let idx = countries.len() as u16;
                countries.push((cc.to_string(), country.to_string(), country_ru.to_string()));
                idx
            });
            let admin1_idx = *admin1_map.entry(admin1).or_insert_with(|| {
                let idx = admin1s.len() as u16;
                admin1s.push((admin1.to_string(), admin1_ru.to_string()));
                idx
            });
            let tz_idx = *tz_map.entry(tz).or_insert_with(|| {
                let idx = timezones.len() as u16;
                timezones.push(tz.to_string());
                idx
            });

            let name_off = names_blob.len() as u32;
            let name_len = name.len() as u16;
            names_blob.extend_from_slice(name.as_bytes());

            let name_ru_off = names_ru_blob.len() as u32;
            let name_ru_len = name_ru.len() as u16;
            names_ru_blob.extend_from_slice(name_ru.as_bytes());

            places.push(CompactPlace {
                geoname_id: id,
                name_off,
                name_len,
                name_ru_off,
                name_ru_len,
                country_idx,
                admin1_idx,
                tz_idx,
                elevation_m: ele,
                population: pop,
                lat,
                lon,
            });
            ecef_points.push(lat_lon_to_ecef(lat, lon));
        }

        let places_by_pop = build_places_by_pop(&places);
        Self::from_parts(
            places,
            places_by_pop,
            names_blob,
            names_ru_blob,
            countries,
            admin1s,
            timezones,
            ecef_points,
        )
        .expect("built-in fallback city table is valid")
    }

    #[allow(clippy::too_many_arguments)]
    fn from_parts(
        places: Vec<CompactPlace>,
        places_by_pop: Vec<u32>,
        names_blob: Vec<u8>,
        names_ru_blob: Vec<u8>,
        countries: Vec<(String, String, String)>,
        admin1s: Vec<(String, String)>,
        timezones: Vec<String>,
        ecef_points: Vec<[f64; 3]>,
    ) -> GrsResult<Self> {
        if places.is_empty() {
            return Err(GrsError::Other(
                "Cannot construct OfflineGeocoder with zero places".to_string(),
            ));
        }
        let tree = ImmutableKdTree::<f64, 3>::builder()
            .with_parallel_construction_threshold(2_048)
            .build_from_slice(&ecef_points)
            .map_err(|e| GrsError::Other(format!("Failed to build 3D ECEF KD-tree: {e:?}")))?;
        debug!(places = places.len(), "built OfflineGeocoder ImmutableKdTree");
        Ok(Self {
            tree,
            places,
            places_by_pop,
            ecef_points,
            names_blob,
            names_ru_blob,
            countries,
            admin1s,
            timezones,
        })
    }

    /// Zero-allocation sub-microsecond nearest-city offline reverse geocoding query.
    pub fn reverse_geocode_ref(&self, lat: f64, lon: f64) -> Option<GeocodedPlaceRef<'_>> {
        if !validate_lat_lon(lat, lon) || self.places.is_empty() {
            return None;
        }
        let query = lat_lon_to_ecef(lat, lon);
        let nearest = self
            .tree
            .query(&query)
            .nearest_one::<SquaredEuclidean<f64>>()
            .execute();
        let idx = nearest.item as usize;
        let distance_km = ecef_sq_dist_to_km(nearest.distance);
        self.materialize_ref(idx, distance_km)
    }

    /// Sub-microsecond nearest-city offline reverse geocoding query returning an owned [`GeocodedPlace`].
    pub fn reverse_geocode(&self, lat: f64, lon: f64) -> Option<GeocodedPlace> {
        self.reverse_geocode_ref(lat, lon)
            .map(|r| r.to_owned_place())
    }

    /// Returns up to `n` nearest places sorted by great-circle distance ascending.
    pub fn reverse_geocode_nearest_n(&self, lat: f64, lon: f64, n: usize) -> Vec<GeocodedPlace> {
        if !validate_lat_lon(lat, lon) || self.places.is_empty() || n == 0 {
            return Vec::new();
        }
        let count = n.min(self.places.len());
        let Some(nz) = NonZeroUsize::new(count) else {
            return Vec::new();
        };
        let query = lat_lon_to_ecef(lat, lon);
        self.tree
            .query(&query)
            .nearest_n::<SquaredEuclidean<f64>>(nz)
            .execute()
            .into_iter()
            .filter_map(|item| {
                self.materialize(item.item as usize, ecef_sq_dist_to_km(item.distance))
            })
            .collect()
    }

    /// Parallel batch reverse geocoding over a slice of `(lat, lon)` coordinates using `rayon`.
    pub fn reverse_geocode_batch(&self, coords: &[(f64, f64)]) -> Vec<Option<GeocodedPlace>> {
        coords
            .par_iter()
            .map(|&(lat, lon)| self.reverse_geocode(lat, lon))
            .collect()
    }

    /// Fast viewport query returning up to `limit` places inside the WGS84 bounding box
    /// with `population >= min_population`, ordered by descending population.
    ///
    /// Scans `places_by_pop` and breaks immediately once population drops below `min_population`.
    /// Handles antimeridian wrap when `min_lon > max_lon`.
    pub fn places_in_bbox(
        &self,
        min_lat: f64,
        max_lat: f64,
        min_lon: f64,
        max_lon: f64,
        min_population: u64,
        limit: usize,
    ) -> Vec<GeocodedPlaceRef<'_>> {
        if limit == 0
            || self.places_by_pop.is_empty()
            || !min_lat.is_finite()
            || !max_lat.is_finite()
            || !min_lon.is_finite()
            || !max_lon.is_finite()
            || min_lat > max_lat
        {
            return Vec::new();
        }

        let wraps = min_lon > max_lon;
        let mut out = Vec::with_capacity(limit.min(128));
        for &raw_idx in &self.places_by_pop {
            let idx = raw_idx as usize;
            let Some(p) = self.places.get(idx) else {
                continue;
            };
            if p.population < min_population {
                break;
            }
            if p.lat < min_lat || p.lat > max_lat {
                continue;
            }
            let lon_ok = if wraps {
                p.lon >= min_lon || p.lon <= max_lon
            } else {
                p.lon >= min_lon && p.lon <= max_lon
            };
            if !lon_ok {
                continue;
            }
            if let Some(place_ref) = self.materialize_ref(idx, 0.0) {
                out.push(place_ref);
                if out.len() >= limit {
                    break;
                }
            }
        }
        out
    }

    fn materialize_ref(&self, idx: usize, distance_km: f64) -> Option<GeocodedPlaceRef<'_>> {
        let p = self.places.get(idx)?;
        let start = p.name_off as usize;
        let end = start + usize::from(p.name_len);
        let name = std::str::from_utf8(self.names_blob.get(start..end)?).ok()?;

        let name_ru = if p.name_ru_len > 0 {
            let rstart = p.name_ru_off as usize;
            let rend = rstart + usize::from(p.name_ru_len);
            std::str::from_utf8(self.names_ru_blob.get(rstart..rend)?)
                .ok()
                .filter(|s| !s.is_empty())
        } else {
            None
        };

        let (country_code, country_name, country_name_ru) = if p.country_idx != MISSING_U16 {
            self.countries
                .get(usize::from(p.country_idx))
                .map(|(c, en, ru)| (c.as_str(), en.as_str(), (!ru.is_empty()).then_some(ru.as_str())))
                .unwrap_or(("", "", None))
        } else {
            ("", "", None)
        };

        let (admin1_name, admin1_name_ru) = if p.admin1_idx != MISSING_U16 {
            self.admin1s
                .get(usize::from(p.admin1_idx))
                .map(|(en, ru)| (Some(en.as_str()), (!ru.is_empty()).then_some(ru.as_str())))
                .unwrap_or((None, None))
        } else {
            (None, None)
        };

        let timezone = if p.tz_idx != MISSING_U16 {
            self.timezones
                .get(usize::from(p.tz_idx))
                .map(String::as_str)
                .unwrap_or("")
        } else {
            ""
        };

        let elevation_m = (p.elevation_m != MISSING_ELE).then_some(f64::from(p.elevation_m));

        Some(GeocodedPlaceRef {
            geoname_id: p.geoname_id,
            name,
            name_ru,
            admin1_name,
            admin1_name_ru,
            country_name,
            country_name_ru,
            country_code,
            timezone,
            elevation_m,
            population: p.population,
            lat: p.lat,
            lon: p.lon,
            distance_km,
        })
    }

    fn materialize(&self, idx: usize, distance_km: f64) -> Option<GeocodedPlace> {
        self.materialize_ref(idx, distance_km)
            .map(|r| r.to_owned_place())
    }
}

fn build_places_by_pop(places: &[CompactPlace]) -> Vec<u32> {
    let mut indices: Vec<u32> = (0..places.len() as u32).collect();
    indices.sort_unstable_by(|&a, &b| {
        let pa = &places[a as usize];
        let pb = &places[b as usize];
        pb.population
            .cmp(&pa.population)
            .then_with(|| pa.geoname_id.cmp(&pb.geoname_id))
    });
    indices
}

fn is_cache_fresh(cache_path: &Path, sources: &[std::path::PathBuf]) -> bool {
    let Ok(cache_meta) = fs::metadata(cache_path) else {
        return false;
    };
    let Ok(cache_time) = cache_meta.modified() else {
        return false;
    };
    for src in sources {
        if !src.is_file() {
            continue;
        }
        if let Ok(src_meta) = fs::metadata(src) {
            if let Ok(src_time) = src_meta.modified() {
                if cache_time < src_time {
                    return false;
                }
            }
        }
    }
    true
}

fn parse_geonames_ele(s: &str) -> Option<i16> {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return None;
    }
    let v: i32 = trimmed.parse().ok()?;
    // GeoNames uses -9999 as missing DEM sentinel.
    if v <= -9000 || v > i32::from(i16::MAX) || v < i32::from(i16::MIN) + 1 {
        return None;
    }
    Some(v as i16)
}

fn write_str_u16<W: Write>(w: &mut W, s: &str) -> std::io::Result<()> {
    let bytes = s.as_bytes();
    let len = bytes.len().min(u16::MAX as usize) as u16;
    w.write_all(&len.to_le_bytes())?;
    w.write_all(&bytes[..usize::from(len)])?;
    Ok(())
}

struct ByteCursor<'a> {
    buf: &'a [u8],
    pos: usize,
    path: &'a str,
}

impl<'a> ByteCursor<'a> {
    fn new(buf: &'a [u8], path: &'a str) -> Self {
        Self { buf, pos: 0, path }
    }

    fn read_bytes(&mut self, n: usize) -> GrsResult<&'a [u8]> {
        let end = self.pos.checked_add(n).ok_or_else(|| GrsError::MalformedMetadata {
            path: self.path.to_string(),
            reason: "Cache integer overflow".to_string(),
        })?;
        let slice = self.buf.get(self.pos..end).ok_or_else(|| GrsError::MalformedMetadata {
            path: self.path.to_string(),
            reason: "Unexpected EOF in .grsgeo cache".to_string(),
        })?;
        self.pos = end;
        Ok(slice)
    }

    fn read_u16(&mut self) -> GrsResult<u16> {
        let b = self.read_bytes(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    fn read_u32(&mut self) -> GrsResult<u32> {
        let b = self.read_bytes(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn read_str_u16(&mut self) -> GrsResult<String> {
        let len = usize::from(self.read_u16()?);
        let bytes = self.read_bytes(len)?;
        std::str::from_utf8(bytes)
            .map(str::to_string)
            .map_err(|_| GrsError::MalformedMetadata {
                path: self.path.to_string(),
                reason: "Invalid UTF-8 in .grsgeo cache".to_string(),
            })
    }
}
