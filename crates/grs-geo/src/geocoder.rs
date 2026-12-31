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
const CACHE_MAGIC: &[u8; 8] = b"GRSGEO02";
const CACHE_VERSION: u32 = 2;
const MISSING_U16: u16 = u16::MAX;
const MISSING_ELE: i16 = i16::MIN;

/// Zero-allocation borrowed view of a resolved offline reverse-geocoding result.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GeocodedPlaceRef<'a> {
    pub geoname_id: u32,
    pub name: &'a str,
    pub admin1_name: Option<&'a str>,
    pub country_name: &'a str,
    pub country_code: &'a str,
    pub timezone: &'a str,
    pub elevation_m: Option<f64>,
    pub population: u64,
    pub lat: f64,
    pub lon: f64,
    pub distance_km: f64,
}

impl GeocodedPlaceRef<'_> {
    /// Materializes an owned [`GeocodedPlace`].
    pub fn to_owned_place(&self) -> GeocodedPlace {
        GeocodedPlace {
            geoname_id: self.geoname_id,
            name: self.name.to_string(),
            admin1_name: self.admin1_name.map(str::to_string),
            country_name: self.country_name.to_string(),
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
    pub admin1_name: Option<String>,
    pub country_name: String,
    pub country_code: String,
    pub timezone: String,
    pub elevation_m: Option<f64>,
    pub population: u64,
    pub lat: f64,
    pub lon: f64,
    pub distance_km: f64,
}

impl GeocodedPlace {
    /// Converts this geocoded place into a `grs_core::LocationInfo` suitable for EXIF/IPTC/XMP tagging.
    pub fn to_location_info(&self) -> LocationInfo {
        LocationInfo {
            sublocation: None,
            city: Some(self.name.clone()),
            state: self.admin1_name.clone(),
            country: Some(self.country_name.clone()),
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
    ecef_points: Vec<[f64; 3]>,
    names_blob: Vec<u8>,
    countries: Vec<(String, String)>, // (ISO2 code, country name)
    admin1s: Vec<String>,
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

    /// Loads GeoNames TSV files from `dir`:
    /// - `cities5000.txt` (or falls back to `cities1000.txt` / `cities15000.txt`)
    /// - `admin1CodesASCII.txt` (optional; enriches `admin1_name`)
    /// - `countryInfo.txt` (optional; enriches `country_name`)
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
        Self::from_geonames_files(
            &cities_path,
            admin1_path.is_file().then_some(admin1_path.as_path()),
            country_path.is_file().then_some(country_path.as_path()),
        )
    }

    /// Parses explicit GeoNames TSV file paths into an [`OfflineGeocoder`].
    pub fn from_geonames_files(
        cities_path: &Path,
        admin1_path: Option<&Path>,
        country_info_path: Option<&Path>,
    ) -> GrsResult<Self> {
        // 1. Parse countryInfo.txt -> ISO2 -> country name
        let mut country_map: HashMap<String, u16> = HashMap::with_capacity(260);
        let mut countries: Vec<(String, String)> = Vec::with_capacity(260);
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
                let mut cols = line.split('\t');
                let Some(code) = cols.next().map(str::trim) else {
                    continue;
                };
                let Some(country_name) = cols.nth(3).map(str::trim) else {
                    continue;
                };
                if !code.is_empty() && !country_map.contains_key(code) && countries.len() < u16::MAX as usize {
                    let idx = countries.len() as u16;
                    country_map.insert(code.to_string(), idx);
                    countries.push((code.to_string(), country_name.to_string()));
                }
            }
        }

        // 2. Parse admin1CodesASCII.txt -> "CC.ADMIN1" -> admin1 index
        let mut admin1_map: HashMap<String, u16> = HashMap::with_capacity(4096);
        let mut admin1s: Vec<String> = Vec::with_capacity(4096);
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
                    admin1s.push(chosen.to_string());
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
                countries.push((cc_s.to_string(), cc_s.to_string()));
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

            places.push(CompactPlace {
                geoname_id,
                name_off,
                name_len,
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

        Self::from_parts(places, names_blob, countries, admin1s, timezones, ecef_points)
    }

    /// Loads from binary cache if it exists and is newer than `cities5000.txt`,
    /// otherwise parses GeoNames TSVs and writes the binary cache for future <15 ms cold loads.
    pub fn load_or_build_cache(geonames_dir: &Path, cache_path: &Path) -> GrsResult<Self> {
        let cities_path = geonames_dir.join("cities5000.txt");
        if cache_path.is_file() {
            let cache_fresh = match (fs::metadata(cache_path), fs::metadata(&cities_path)) {
                (Ok(cm), Ok(tm)) => match (cm.modified(), tm.modified()) {
                    (Ok(ct), Ok(tt)) => ct >= tt,
                    _ => true,
                },
                (Ok(_), Err(_)) => true,
                _ => false,
            };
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

    /// Saves the indexed geocoder into a compact `.grsgeo` binary cache file.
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

        for (code, name) in &self.countries {
            write_str_u16(&mut w, code).map_err(write_err)?;
            write_str_u16(&mut w, name).map_err(write_err)?;
        }
        for a in &self.admin1s {
            write_str_u16(&mut w, a).map_err(write_err)?;
        }
        for tz in &self.timezones {
            write_str_u16(&mut w, tz).map_err(write_err)?;
        }
        w.write_all(&self.names_blob).map_err(write_err)?;

        for p in &self.places {
            w.write_all(&p.geoname_id.to_le_bytes()).map_err(write_err)?;
            w.write_all(&p.name_off.to_le_bytes()).map_err(write_err)?;
            w.write_all(&p.name_len.to_le_bytes()).map_err(write_err)?;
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

    /// Loads an [`OfflineGeocoder`] from a compact `.grsgeo` binary cache file (<15 ms for 70k cities).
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

        let mut countries = Vec::with_capacity(num_countries);
        for _ in 0..num_countries {
            let code = cur.read_str_u16()?;
            let name = cur.read_str_u16()?;
            countries.push((code, name));
        }

        let mut admin1s = Vec::with_capacity(num_admin1);
        for _ in 0..num_admin1 {
            admin1s.push(cur.read_str_u16()?);
        }

        let mut timezones = Vec::with_capacity(num_tz);
        for _ in 0..num_tz {
            timezones.push(cur.read_str_u16()?);
        }

        let names_blob = cur.read_bytes(blob_len)?.to_vec();

        const RECORD_BYTES: usize = 4 + 4 + 2 + 2 + 2 + 2 + 2 + 8 + 8 + 8; // 42 bytes
        const ECEF_BYTES: usize = 24; // 3 * f64
        let records_raw = cur.read_bytes(num_places.saturating_mul(RECORD_BYTES))?;
        let ecef_raw = cur.read_bytes(num_places.saturating_mul(ECEF_BYTES))?;
        let (chunks, _) = records_raw.as_chunks::<RECORD_BYTES>();
        let (ecef_chunks, _) = ecef_raw.as_chunks::<ECEF_BYTES>();

        let blob_len_total = names_blob.len();
        let (places_res, ecef_points): (Result<Vec<CompactPlace>, ()>, Vec<[f64; 3]>) = rayon::join(
            || {
                let mut places = Vec::with_capacity(num_places);
                for chunk in chunks {
                    let geoname_id = u32::from_le_bytes(chunk[0..4].try_into().unwrap());
                    let name_off = u32::from_le_bytes(chunk[4..8].try_into().unwrap());
                    let name_len = u16::from_le_bytes(chunk[8..10].try_into().unwrap());
                    let country_idx = u16::from_le_bytes(chunk[10..12].try_into().unwrap());
                    let admin1_idx = u16::from_le_bytes(chunk[12..14].try_into().unwrap());
                    let tz_idx = u16::from_le_bytes(chunk[14..16].try_into().unwrap());
                    let elevation_m = i16::from_le_bytes(chunk[16..18].try_into().unwrap());
                    let population = u64::from_le_bytes(chunk[18..26].try_into().unwrap());
                    let lat = f64::from_le_bytes(chunk[26..34].try_into().unwrap());
                    let lon = f64::from_le_bytes(chunk[34..42].try_into().unwrap());

                    if (name_off as usize).saturating_add(usize::from(name_len)) > blob_len_total {
                        return Err(());
                    }

                    places.push(CompactPlace {
                        geoname_id,
                        name_off,
                        name_len,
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
                pts
            },
        );

        let places = places_res.map_err(|()| GrsError::MalformedMetadata {
            path: pstr,
            reason: "Corrupted place name offset in .grsgeo".to_string(),
        })?;

        Self::from_parts(places, names_blob, countries, admin1s, timezones, ecef_points)
    }

    /// Creates a lightweight built-in fallback geocoder containing major world capitals and hubs
    /// when external `data/geonames` files are absent (e.g., isolated unit test environments).
    pub fn builtin_fallback() -> Self {
        #[allow(clippy::type_complexity)]
        const BUILTIN_CITIES: &[(u32, &str, &str, &str, &str, &str, i16, u64, f64, f64)] = &[
            (524901, "Moscow", "Moscow", "Russia", "RU", "Europe/Moscow", 144, 13_010_112, 55.7522, 37.6156),
            (498817, "Saint Petersburg", "St.-Petersburg", "Russia", "RU", "Europe/Moscow", 12, 5_601_911, 59.9386, 30.3141),
            (2643743, "London", "England", "United Kingdom", "GB", "Europe/London", 25, 8_961_989, 51.5085, -0.1257),
            (2988507, "Paris", "Ile-de-France", "France", "FR", "Europe/Paris", 42, 2_138_551, 48.8534, 2.3488),
            (2950159, "Berlin", "State of Berlin", "Germany", "DE", "Europe/Berlin", 43, 3_426_354, 52.5244, 13.4105),
            (3169070, "Rome", "Lazio", "Italy", "IT", "Europe/Rome", 37, 2_318_895, 41.8919, 12.5113),
            (3117735, "Madrid", "Madrid", "Spain", "ES", "Europe/Madrid", 657, 3_255_944, 40.4165, -3.7026),
            (2759794, "Amsterdam", "North Holland", "Netherlands", "NL", "Europe/Amsterdam", 2, 741_636, 52.3740, 4.8897),
            (2657896, "Zurich", "Zurich", "Switzerland", "CH", "Europe/Zurich", 408, 341_730, 47.3667, 8.5500),
            (2761369, "Vienna", "Vienna", "Austria", "AT", "Europe/Vienna", 171, 1_691_468, 48.2085, 16.3721),
            (3067696, "Prague", "Prague", "Czechia", "CZ", "Europe/Prague", 235, 1_165_581, 50.0880, 14.4208),
            (756135, "Warsaw", "Masovia", "Poland", "PL", "Europe/Warsaw", 113, 1_702_139, 52.2298, 21.0118),
            (2673730, "Stockholm", "Stockholm", "Sweden", "SE", "Europe/Stockholm", 28, 1_515_017, 59.3326, 18.0649),
            (3413829, "Reykjavik", "Capital Region", "Iceland", "IS", "Atlantic/Reykjavik", 15, 118_918, 64.1355, -21.8954),
            (745044, "Istanbul", "Istanbul", "Turkey", "TR", "Europe/Istanbul", 40, 14_804_116, 41.0138, 28.9497),
            (5128581, "New York City", "New York", "United States", "US", "America/New_York", 10, 8_804_190, 40.7143, -74.0060),
            (5368361, "Los Angeles", "California", "United States", "US", "America/Los_Angeles", 89, 3_898_747, 34.0522, -118.2437),
            (5391959, "San Francisco", "California", "United States", "US", "America/Los_Angeles", 16, 873_965, 37.7749, -122.4194),
            (4887398, "Chicago", "Illinois", "United States", "US", "America/Chicago", 181, 2_746_388, 41.8500, -87.6501),
            (5809844, "Seattle", "Washington", "United States", "US", "America/Los_Angeles", 56, 737_015, 47.6062, -122.3321),
            (5879400, "Anchorage", "Alaska", "United States", "US", "America/Anchorage", 31, 291_247, 61.2181, -149.9003),
            (5856195, "Honolulu", "Hawaii", "United States", "US", "Pacific/Honolulu", 6, 350_964, 21.3069, -157.8583),
            (6167865, "Toronto", "Ontario", "Canada", "CA", "America/Toronto", 76, 2_600_000, 43.7001, -79.4163),
            (6173331, "Vancouver", "British Columbia", "Canada", "CA", "America/Vancouver", 2, 600_000, 49.2497, -123.1193),
            (3530597, "Mexico City", "Mexico City", "Mexico", "MX", "America/Mexico_City", 2240, 12_294_193, 19.4285, -99.1277),
            (3448439, "Sao Paulo", "Sao Paulo", "Brazil", "BR", "America/Sao_Paulo", 769, 10_021_295, -23.5475, -46.6361),
            (3435910, "Buenos Aires", "Buenos Aires F.D.", "Argentina", "AR", "America/Argentina/Buenos_Aires", 25, 13_076_300, -34.6132, -58.3772),
            (3871336, "Santiago", "Santiago Metropolitan", "Chile", "CL", "America/Santiago", 570, 4_837_295, -33.4569, -70.6483),
            (1850147, "Tokyo", "Tokyo", "Japan", "JP", "Asia/Tokyo", 44, 9_733_276, 35.6895, 139.6917),
            (1853909, "Osaka", "Osaka", "Japan", "JP", "Asia/Tokyo", 20, 2_753_862, 34.6937, 135.5022),
            (1835848, "Seoul", "Seoul", "South Korea", "KR", "Asia/Seoul", 38, 10_349_312, 37.5660, 126.9784),
            (1816670, "Beijing", "Beijing", "China", "CN", "Asia/Shanghai", 49, 18_960_744, 39.9075, 116.3972),
            (1796236, "Shanghai", "Shanghai", "China", "CN", "Asia/Shanghai", 12, 22_315_474, 31.2222, 121.4581),
            (1819729, "Hong Kong", "Central and Western", "Hong Kong", "HK", "Asia/Hong_Kong", 32, 7_482_500, 22.2783, 114.1747),
            (1880252, "Singapore", "Central Singapore", "Singapore", "SG", "Asia/Singapore", 15, 5_638_700, 1.2897, 103.8501),
            (1609350, "Bangkok", "Bangkok", "Thailand", "TH", "Asia/Bangkok", 5, 5_104_476, 13.7540, 100.5014),
            (1275339, "Mumbai", "Maharashtra", "India", "IN", "Asia/Kolkata", 14, 12_691_836, 19.0728, 72.8826),
            (1273294, "Delhi", "Delhi", "India", "IN", "Asia/Kolkata", 227, 10_927_986, 28.6519, 77.2315),
            (292223, "Dubai", "Dubai", "United Arab Emirates", "AE", "Asia/Dubai", 5, 2_956_587, 25.0772, 55.3093),
            (360630, "Cairo", "Cairo", "Egypt", "EG", "Africa/Cairo", 23, 9_606_916, 30.0626, 31.2497),
            (993800, "Johannesburg", "Gauteng", "South Africa", "ZA", "Africa/Johannesburg", 1753, 2_026_469, -26.2023, 28.0436),
            (184745, "Nairobi", "Nairobi Area", "Kenya", "KE", "Africa/Nairobi", 1661, 4_397_073, -1.2833, 36.8167),
            (2147714, "Sydney", "New South Wales", "Australia", "AU", "Australia/Sydney", 19, 4_627_345, -33.8678, 151.2073),
            (2158177, "Melbourne", "Victoria", "Australia", "AU", "Australia/Melbourne", 31, 4_246_375, -37.8140, 144.9633),
            (2193733, "Auckland", "Auckland", "New Zealand", "NZ", "Pacific/Auckland", 26, 1_346_091, -36.8485, 174.7633),
        ];

        let mut places = Vec::with_capacity(BUILTIN_CITIES.len());
        let mut names_blob = Vec::with_capacity(1024);
        let mut countries = Vec::new();
        let mut admin1s = Vec::new();
        let mut timezones = Vec::new();
        let mut ecef_points = Vec::with_capacity(BUILTIN_CITIES.len());

        let mut country_map: HashMap<&str, u16> = HashMap::new();
        let mut admin1_map: HashMap<&str, u16> = HashMap::new();
        let mut tz_map: HashMap<&str, u16> = HashMap::new();

        for &(id, name, admin1, country, cc, tz, ele, pop, lat, lon) in BUILTIN_CITIES {
            let country_idx = *country_map.entry(cc).or_insert_with(|| {
                let idx = countries.len() as u16;
                countries.push((cc.to_string(), country.to_string()));
                idx
            });
            let admin1_idx = *admin1_map.entry(admin1).or_insert_with(|| {
                let idx = admin1s.len() as u16;
                admin1s.push(admin1.to_string());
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

            places.push(CompactPlace {
                geoname_id: id,
                name_off,
                name_len,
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

        Self::from_parts(places, names_blob, countries, admin1s, timezones, ecef_points)
            .expect("built-in fallback city table is valid")
    }

    fn from_parts(
        places: Vec<CompactPlace>,
        names_blob: Vec<u8>,
        countries: Vec<(String, String)>,
        admin1s: Vec<String>,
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
            ecef_points,
            names_blob,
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

    fn materialize_ref(&self, idx: usize, distance_km: f64) -> Option<GeocodedPlaceRef<'_>> {
        let p = self.places.get(idx)?;
        let start = p.name_off as usize;
        let end = start + usize::from(p.name_len);
        let name = std::str::from_utf8(self.names_blob.get(start..end)?).ok()?;

        let (country_code, country_name) = if p.country_idx != MISSING_U16 {
            self.countries
                .get(usize::from(p.country_idx))
                .map(|(c, n)| (c.as_str(), n.as_str()))
                .unwrap_or(("", ""))
        } else {
            ("", "")
        };

        let admin1_name = if p.admin1_idx != MISSING_U16 {
            self.admin1s.get(usize::from(p.admin1_idx)).map(String::as_str)
        } else {
            None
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
            admin1_name,
            country_name,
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
