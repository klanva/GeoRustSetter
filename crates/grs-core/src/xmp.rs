use std::io::{Cursor, Write};
use std::path::Path;

use quick_xml::events::{BytesEnd, BytesStart, BytesText, Event};
use quick_xml::name::ResolveResult;
use quick_xml::{NsReader, Reader, Writer};
use serde::{Deserialize, Serialize};

use crate::error::{GrsError, GrsResult};
use crate::model::{
    EditorialInfo, FieldPatch, GeoPoint, HeadingRef, LocationInfo, MetadataPatch, PhotoRecord,
};

pub const NS_RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
pub const NS_EXIF: &str = "http://ns.adobe.com/exif/1.0/";
pub const NS_PHOTOSHOP: &str = "http://ns.adobe.com/photoshop/1.0/";
pub const NS_IPTC_CORE: &str = "http://iptc.org/std/Iptc4xmpCore/1.0/xmlns/";
pub const NS_DC: &str = "http://purl.org/dc/elements/1.1/";
pub const NS_XMP: &str = "http://ns.adobe.com/xap/1.0/";
pub const NS_GEOSETTTER: &str = "http://ns.geosetter.com/1.0/";

/// Standard JPEG APP1 XMP identifier prefix (`http://ns.adobe.com/xap/1.0/\0`).
pub const JPEG_XMP_PREFIX: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";

/// Default whitespace padding bytes inside embedded JPEG `<?xpacket?>` blocks
/// so future edits can update XMP in place without rewriting scan bytes.
pub const DEFAULT_EMBEDDED_XMP_PADDING: usize = 2048;

/// Structured metadata extracted from or serialized to an XMP packet.
///
/// Preserves unknown XMP namespaces, attributes, and child XML elements
/// (such as Lightroom `crs:*`, `dc:creator`, `dc:rights`, `lr:hierarchicalSubject`,
/// `xmpMM:*`, `xmp:Label`) verbatim across read → patch → write round-trips.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct XmpData {
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    pub altitude_m: Option<f64>,
    pub heading_deg: Option<f64>,
    pub heading_ref: Option<HeadingRef>,
    pub dest_lat: Option<f64>,
    pub dest_lon: Option<f64>,
    pub gps_timestamp_utc: Option<String>,
    pub location: LocationInfo,
    pub editorial: EditorialInfo,
    pub date_created: Option<String>,
    /// Preserved unknown `xmlns:<prefix>="<uri>"` declarations from source XMP.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub preserved_namespaces: Vec<(String, String)>,
    /// Preserved unknown attributes on `<rdf:Description ...>` (e.g. `crs:Exposure2012="+0.50"`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub preserved_attrs: Vec<(String, String)>,
    /// Preserved unknown child XML subtrees inside `<rdf:Description>` (e.g. `<dc:creator>`, `<crs:ToneCurvePV2012>`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub preserved_elements: Vec<String>,
}

impl XmpData {
    pub fn is_empty(&self) -> bool {
        self.lat.is_none()
            && self.lon.is_none()
            && self.altitude_m.is_none()
            && self.heading_deg.is_none()
            && self.dest_lat.is_none()
            && self.dest_lon.is_none()
            && self.location.is_empty()
            && self.editorial.title.is_none()
            && self.editorial.caption.is_none()
            && self.editorial.keywords.is_empty()
            && self.editorial.rating.is_none()
            && self.editorial.foreign_keys.is_empty()
            && self.date_created.is_none()
            && self.preserved_attrs.is_empty()
            && self.preserved_elements.is_empty()
    }

    /// Build a `GeoPoint` if both latitude and longitude are present.
    pub fn to_geo_point(&self) -> Option<GeoPoint> {
        let (lat, lon) = (self.lat?, self.lon?);
        Some(GeoPoint {
            lat,
            lon,
            altitude_m: self.altitude_m,
            heading_deg: self.heading_deg,
            heading_ref: self.heading_ref,
            dest_lat: self.dest_lat,
            dest_lon: self.dest_lon,
            gps_timestamp_utc: self.gps_timestamp_utc.clone(),
        })
    }

    /// Build `XmpData` from an existing `PhotoRecord`.
    pub fn from_photo_record(record: &PhotoRecord) -> Self {
        let mut xmp = Self {
            location: record.location.clone(),
            editorial: record.editorial.clone(),
            date_created: record
                .taken_at
                .as_deref()
                .map(|dt| exif_or_iso_to_xmp_date(dt, record.tz_offset.as_deref())),
            ..Default::default()
        };
        if let Some(geo) = &record.geo {
            xmp.lat = Some(geo.lat);
            xmp.lon = Some(geo.lon);
            xmp.altitude_m = geo.altitude_m;
            xmp.heading_deg = geo.heading_deg;
            xmp.heading_ref = geo.heading_ref;
            xmp.dest_lat = geo.dest_lat;
            xmp.dest_lon = geo.dest_lon;
            xmp.gps_timestamp_utc = geo.gps_timestamp_utc.clone();
        }
        xmp
    }

    /// Merge non-empty values from `other` into `self` (`other` wins).
    pub fn merge_from(&mut self, other: &XmpData) {
        if other.lat.is_some() {
            self.lat = other.lat;
        }
        if other.lon.is_some() {
            self.lon = other.lon;
        }
        if other.altitude_m.is_some() {
            self.altitude_m = other.altitude_m;
        }
        if other.heading_deg.is_some() {
            self.heading_deg = other.heading_deg;
        }
        if other.heading_ref.is_some() {
            self.heading_ref = other.heading_ref;
        }
        if other.dest_lat.is_some() {
            self.dest_lat = other.dest_lat;
        }
        if other.dest_lon.is_some() {
            self.dest_lon = other.dest_lon;
        }
        if other.gps_timestamp_utc.is_some() {
            self.gps_timestamp_utc = other.gps_timestamp_utc.clone();
        }
        if other.location.sublocation.is_some() {
            self.location.sublocation = other.location.sublocation.clone();
        }
        if other.location.city.is_some() {
            self.location.city = other.location.city.clone();
        }
        if other.location.state.is_some() {
            self.location.state = other.location.state.clone();
        }
        if other.location.country.is_some() {
            self.location.country = other.location.country.clone();
        }
        if other.location.country_code.is_some() {
            self.location.country_code = other.location.country_code.clone();
        }
        if other.editorial.title.is_some() {
            self.editorial.title = other.editorial.title.clone();
        }
        if other.editorial.caption.is_some() {
            self.editorial.caption = other.editorial.caption.clone();
        }
        if !other.editorial.keywords.is_empty() {
            self.editorial.keywords = other.editorial.keywords.clone();
        }
        if other.editorial.rating.is_some() {
            self.editorial.rating = other.editorial.rating;
        }
        if !other.editorial.foreign_keys.is_empty() {
            self.editorial.foreign_keys = other.editorial.foreign_keys.clone();
        }
        if other.date_created.is_some() {
            self.date_created = other.date_created.clone();
        }
        for (k, v) in &other.preserved_namespaces {
            if !self.preserved_namespaces.iter().any(|(ek, _)| ek == k) {
                self.preserved_namespaces.push((k.clone(), v.clone()));
            }
        }
        for (k, v) in &other.preserved_attrs {
            if let Some((_, existing)) = self.preserved_attrs.iter_mut().find(|(ek, _)| ek == k) {
                *existing = v.clone();
            } else {
                self.preserved_attrs.push((k.clone(), v.clone()));
            }
        }
        for elem in &other.preserved_elements {
            if !self.preserved_elements.iter().any(|e| e == elem) {
                self.preserved_elements.push(elem.clone());
            }
        }
    }

    /// Overlay this XMP packet onto a `PhotoRecord` (used for embedded XMP and sidecar override).
    pub fn apply_to_photo_record(&self, record: &mut PhotoRecord) {
        if let (Some(lat), Some(lon)) = (self.lat, self.lon) {
            let mut geo = record.geo.clone().unwrap_or_default();
            geo.lat = lat;
            geo.lon = lon;
            if self.altitude_m.is_some() {
                geo.altitude_m = self.altitude_m;
            }
            if self.heading_deg.is_some() {
                geo.heading_deg = self.heading_deg;
            }
            if self.heading_ref.is_some() {
                geo.heading_ref = self.heading_ref;
            }
            if self.dest_lat.is_some() {
                geo.dest_lat = self.dest_lat;
            }
            if self.dest_lon.is_some() {
                geo.dest_lon = self.dest_lon;
            }
            if self.gps_timestamp_utc.is_some() {
                geo.gps_timestamp_utc = self.gps_timestamp_utc.clone();
            }
            record.geo = Some(geo);
        } else if let Some(geo) = record.geo.as_mut() {
            if self.altitude_m.is_some() {
                geo.altitude_m = self.altitude_m;
            }
            if self.heading_deg.is_some() {
                geo.heading_deg = self.heading_deg;
            }
            if self.heading_ref.is_some() {
                geo.heading_ref = self.heading_ref;
            }
            if self.dest_lat.is_some() {
                geo.dest_lat = self.dest_lat;
            }
            if self.dest_lon.is_some() {
                geo.dest_lon = self.dest_lon;
            }
        }

        if self.location.sublocation.is_some() {
            record.location.sublocation = self.location.sublocation.clone();
        }
        if self.location.city.is_some() {
            record.location.city = self.location.city.clone();
        }
        if self.location.state.is_some() {
            record.location.state = self.location.state.clone();
        }
        if self.location.country.is_some() {
            record.location.country = self.location.country.clone();
        }
        if self.location.country_code.is_some() {
            record.location.country_code = self.location.country_code.clone();
        }
        if self.editorial.title.is_some() {
            record.editorial.title = self.editorial.title.clone();
        }
        if self.editorial.caption.is_some() {
            record.editorial.caption = self.editorial.caption.clone();
        }
        if !self.editorial.keywords.is_empty() {
            record.editorial.keywords = self.editorial.keywords.clone();
        }
        if self.editorial.rating.is_some() {
            record.editorial.rating = self.editorial.rating;
        }
        if !self.editorial.foreign_keys.is_empty() {
            record.editorial.foreign_keys = self.editorial.foreign_keys.clone();
        }
        if let Some(dc) = &self.date_created {
            if record.taken_at.is_none() {
                record.taken_at = Some(dc.clone());
            }
        }
    }

    /// Apply a `MetadataPatch` directly onto this `XmpData`.
    pub fn apply_patch(
        &mut self,
        patch: &MetadataPatch,
        auto_add_location_to_keywords: bool,
    ) -> GrsResult<()> {
        validate_patch_coords(patch)?;

        patch.lat.clone().apply_to(&mut self.lat);
        patch.lon.clone().apply_to(&mut self.lon);
        patch.altitude_m.clone().apply_to(&mut self.altitude_m);
        patch.heading_deg.clone().apply_to(&mut self.heading_deg);
        patch.heading_ref.clone().apply_to(&mut self.heading_ref);
        patch.dest_lat.clone().apply_to(&mut self.dest_lat);
        patch.dest_lon.clone().apply_to(&mut self.dest_lon);

        if self.heading_deg.is_some() && self.heading_ref.is_none() {
            self.heading_ref = Some(HeadingRef::TrueNorth);
        }
        if self.heading_deg.is_none() {
            self.heading_ref = None;
        }

        patch
            .sublocation
            .clone()
            .apply_to(&mut self.location.sublocation);
        patch.city.clone().apply_to(&mut self.location.city);
        patch.state.clone().apply_to(&mut self.location.state);
        patch.country.clone().apply_to(&mut self.location.country);
        patch
            .country_code
            .clone()
            .apply_to(&mut self.location.country_code);

        patch.title.clone().apply_to(&mut self.editorial.title);
        patch.caption.clone().apply_to(&mut self.editorial.caption);
        patch.rating.clone().apply_to(&mut self.editorial.rating);

        if let Some(repl) = &patch.keywords_replace {
            self.editorial.keywords = dedup_strings(repl.iter().cloned());
        }
        for kw in &patch.keywords_add {
            let trimmed = kw.trim();
            if !trimmed.is_empty() && !self.editorial.keywords.iter().any(|k| k == trimmed) {
                self.editorial.keywords.push(trimmed.to_string());
            }
        }
        if !patch.keywords_remove.is_empty() {
            self.editorial
                .keywords
                .retain(|k| !patch.keywords_remove.iter().any(|r| r == k));
        }

        if auto_add_location_to_keywords {
            for candidate in [
                &self.location.country,
                &self.location.state,
                &self.location.city,
                &self.location.sublocation,
            ]
            .into_iter()
            .flatten()
            {
                let trimmed = candidate.trim();
                if !trimmed.is_empty() && !self.editorial.keywords.iter().any(|k| k == trimmed) {
                    self.editorial.keywords.push(trimmed.to_string());
                }
            }
        }

        if let Some(repl) = &patch.foreign_keys_replace {
            self.editorial.foreign_keys = dedup_strings(repl.iter().cloned());
        }
        for fk in &patch.foreign_keys_add {
            let trimmed = fk.trim();
            if !trimmed.is_empty() && !self.editorial.foreign_keys.iter().any(|k| k == trimmed) {
                self.editorial.foreign_keys.push(trimmed.to_string());
            }
        }

        if let Some(shift) = patch.date_shift_secs {
            if let Some(dt) = &self.date_created {
                if let Some(shifted) = shift_xmp_date(dt, shift) {
                    self.date_created = Some(shifted);
                }
            }
        }

        match &patch.tz_offset {
            FieldPatch::Unchanged => {}
            FieldPatch::Set(tz) => {
                if let Some(dt) = &self.date_created {
                    self.date_created = Some(replace_xmp_tz(dt, Some(tz)));
                }
            }
            FieldPatch::Clear => {
                if let Some(dt) = &self.date_created {
                    self.date_created = Some(replace_xmp_tz(dt, None));
                }
            }
        }

        Ok(())
    }
}

pub(crate) fn validate_patch_coords(patch: &MetadataPatch) -> GrsResult<()> {
    if let FieldPatch::Set(lat) = patch.lat {
        if !lat.is_finite() || !(-90.0..=90.0).contains(&lat) {
            let lon = match patch.lon {
                FieldPatch::Set(l) => l,
                _ => 0.0,
            };
            return Err(GrsError::InvalidCoordinates { lat, lon });
        }
    }
    if let FieldPatch::Set(lon) = patch.lon {
        if !lon.is_finite() || !(-180.0..=180.0).contains(&lon) {
            let lat = match patch.lat {
                FieldPatch::Set(l) => l,
                _ => 0.0,
            };
            return Err(GrsError::InvalidCoordinates { lat, lon });
        }
    }
    if let FieldPatch::Set(lat) = patch.dest_lat {
        if !lat.is_finite() || !(-90.0..=90.0).contains(&lat) {
            let lon = match patch.dest_lon {
                FieldPatch::Set(l) => l,
                _ => 0.0,
            };
            return Err(GrsError::InvalidCoordinates { lat, lon });
        }
    }
    if let FieldPatch::Set(lon) = patch.dest_lon {
        if !lon.is_finite() || !(-180.0..=180.0).contains(&lon) {
            let lat = match patch.dest_lat {
                FieldPatch::Set(l) => l,
                _ => 0.0,
            };
            return Err(GrsError::InvalidCoordinates { lat, lon });
        }
    }
    Ok(())
}

fn dedup_strings(iter: impl Iterator<Item = String>) -> Vec<String> {
    let mut out = Vec::new();
    for s in iter {
        let trimmed = s.trim();
        if !trimmed.is_empty() && !out.iter().any(|existing| existing == trimmed) {
            out.push(trimmed.to_string());
        }
    }
    out
}

/// Namespaces emitted explicitly by `serialize_xmp` on `<rdf:Description>`.
const BUILTIN_DESC_XMLNS: &[(&str, &str)] = &[
    ("xmlns:exif", NS_EXIF),
    ("xmlns:photoshop", NS_PHOTOSHOP),
    ("xmlns:Iptc4xmpCore", NS_IPTC_CORE),
    ("xmlns:dc", NS_DC),
    ("xmlns:xmp", NS_XMP),
    ("xmlns:geosetter", NS_GEOSETTTER),
];

fn is_managed_property(ns: Option<&str>, local: &str) -> bool {
    matches!(
        (ns, local),
        (
            Some(NS_EXIF),
            "GPSLatitude"
                | "GPSLongitude"
                | "GPSAltitude"
                | "GPSAltitudeRef"
                | "GPSImgDirection"
                | "GPSImgDirectionRef"
                | "GPSDestLatitude"
                | "GPSDestLongitude"
                | "GPSTimeStamp"
        ) | (Some(NS_PHOTOSHOP), "City" | "State" | "Country" | "DateCreated")
            | (Some(NS_IPTC_CORE), "Location" | "CountryCode")
            | (Some(NS_XMP), "Rating")
            | (Some(NS_DC), "title" | "description" | "subject")
            | (Some(NS_GEOSETTTER), "ForeignKeys")
    )
}

fn is_builtin_xmlns_decl(key: &str, value: &str) -> bool {
    if key == "xmlns:rdf" || key == "xmlns:x" || key == "xmlns:xml" {
        return true;
    }
    BUILTIN_DESC_XMLNS
        .iter()
        .any(|&(k, v)| k == key && v == value)
}

/// Parse an XMP packet (either raw XML or wrapped in `<?xpacket?>`) using `quick-xml`,
/// extracting managed GeoRustSetter fields while capturing all unknown namespaces,
/// `<rdf:Description>` attributes, and child XML elements verbatim for lossless round-trips.
pub fn parse_xmp(xml_bytes: &[u8]) -> GrsResult<XmpData> {
    // Strip UTF-8 BOM if present at start
    let slice = xml_bytes
        .strip_prefix(&[0xEF, 0xBB, 0xBF])
        .unwrap_or(xml_bytes);
    let xml_str = std::str::from_utf8(slice).map_err(|e| GrsError::MalformedMetadata {
        path: "<xmp>".into(),
        reason: format!("Invalid UTF-8 in XMP packet: {e}"),
    })?;

    let mut reader = NsReader::from_str(xml_str);
    reader.config_mut().trim_text(false);

    let mut data = XmpData::default();
    let mut raw_alt: Option<f64> = None;
    let mut raw_alt_ref: Option<u8> = None;

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum PropContext {
        None,
        Simple(SimpleProp),
        Bag(BagProp),
        Alt(AltProp),
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum SimpleProp {
        GpsLat,
        GpsLon,
        GpsAlt,
        GpsAltRef,
        GpsImgDir,
        GpsImgDirRef,
        GpsDestLat,
        GpsDestLon,
        GpsTimestamp,
        City,
        State,
        Country,
        DateCreated,
        Sublocation,
        CountryCode,
        Rating,
        Title,
        Description,
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum BagProp {
        Keywords,
        ForeignKeys,
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum AltProp {
        Title,
        Description,
    }

    let mut stack: Vec<(Option<String>, String)> = Vec::new();
    let mut active_prop = PropContext::None;
    let mut in_li = false;
    let mut text_buf = String::new();

    // Unknown child subtree capture (when a direct child of <rdf:Description> is not managed)
    let mut unknown_capture_depth: usize = 0;
    let mut unknown_writer: Option<Writer<Cursor<Vec<u8>>>> = None;

    let apply_simple = |prop: SimpleProp,
                        val: &str,
                        data: &mut XmpData,
                        raw_alt: &mut Option<f64>,
                        raw_alt_ref: &mut Option<u8>| {
        let trimmed = val.trim();
        if trimmed.is_empty() {
            return;
        }
        match prop {
            SimpleProp::GpsLat => {
                if let Some(v) = parse_xmp_coordinate(trimmed, true) {
                    data.lat = Some(v);
                }
            }
            SimpleProp::GpsLon => {
                if let Some(v) = parse_xmp_coordinate(trimmed, false) {
                    data.lon = Some(v);
                }
            }
            SimpleProp::GpsAlt => {
                if let Some(v) = parse_xmp_rational_or_float(trimmed) {
                    *raw_alt = Some(v);
                }
            }
            SimpleProp::GpsAltRef => {
                if let Ok(r) = trimmed.parse::<u8>() {
                    *raw_alt_ref = Some(r);
                }
            }
            SimpleProp::GpsImgDir => {
                if let Some(v) = parse_xmp_rational_or_float(trimmed) {
                    data.heading_deg = Some(v);
                }
            }
            SimpleProp::GpsImgDirRef => {
                data.heading_ref = match trimmed.to_ascii_uppercase().as_str() {
                    "M" => Some(HeadingRef::MagneticNorth),
                    "T" => Some(HeadingRef::TrueNorth),
                    _ => data.heading_ref,
                };
            }
            SimpleProp::GpsDestLat => {
                if let Some(v) = parse_xmp_coordinate(trimmed, true) {
                    data.dest_lat = Some(v);
                }
            }
            SimpleProp::GpsDestLon => {
                if let Some(v) = parse_xmp_coordinate(trimmed, false) {
                    data.dest_lon = Some(v);
                }
            }
            SimpleProp::GpsTimestamp => {
                data.gps_timestamp_utc = Some(trimmed.to_string());
            }
            SimpleProp::City => data.location.city = Some(trimmed.to_string()),
            SimpleProp::State => data.location.state = Some(trimmed.to_string()),
            SimpleProp::Country => data.location.country = Some(trimmed.to_string()),
            SimpleProp::DateCreated => data.date_created = Some(trimmed.to_string()),
            SimpleProp::Sublocation => data.location.sublocation = Some(trimmed.to_string()),
            SimpleProp::CountryCode => data.location.country_code = Some(trimmed.to_string()),
            SimpleProp::Rating => {
                if let Ok(r) = trimmed.parse::<i8>() {
                    data.editorial.rating = Some(r);
                }
            }
            SimpleProp::Title => data.editorial.title = Some(trimmed.to_string()),
            SimpleProp::Description => data.editorial.caption = Some(trimmed.to_string()),
        }
    };

    let classify_simple = |ns: Option<&str>, local: &str| -> Option<SimpleProp> {
        match (ns, local) {
            (Some(NS_EXIF), "GPSLatitude") => Some(SimpleProp::GpsLat),
            (Some(NS_EXIF), "GPSLongitude") => Some(SimpleProp::GpsLon),
            (Some(NS_EXIF), "GPSAltitude") => Some(SimpleProp::GpsAlt),
            (Some(NS_EXIF), "GPSAltitudeRef") => Some(SimpleProp::GpsAltRef),
            (Some(NS_EXIF), "GPSImgDirection") => Some(SimpleProp::GpsImgDir),
            (Some(NS_EXIF), "GPSImgDirectionRef") => Some(SimpleProp::GpsImgDirRef),
            (Some(NS_EXIF), "GPSDestLatitude") => Some(SimpleProp::GpsDestLat),
            (Some(NS_EXIF), "GPSDestLongitude") => Some(SimpleProp::GpsDestLon),
            (Some(NS_EXIF), "GPSTimeStamp") => Some(SimpleProp::GpsTimestamp),
            (Some(NS_PHOTOSHOP), "City") => Some(SimpleProp::City),
            (Some(NS_PHOTOSHOP), "State") => Some(SimpleProp::State),
            (Some(NS_PHOTOSHOP), "Country") => Some(SimpleProp::Country),
            (Some(NS_PHOTOSHOP), "DateCreated") => Some(SimpleProp::DateCreated),
            (Some(NS_IPTC_CORE), "Location") => Some(SimpleProp::Sublocation),
            (Some(NS_IPTC_CORE), "CountryCode") => Some(SimpleProp::CountryCode),
            (Some(NS_XMP), "Rating") => Some(SimpleProp::Rating),
            _ => None,
        }
    };

    let record_namespace_decl = |key: &str, val: &str, data: &mut XmpData| {
        if key.starts_with("xmlns:") && !is_builtin_xmlns_decl(key, val) {
            if let Some((_, existing)) = data
                .preserved_namespaces
                .iter_mut()
                .find(|(ek, _)| ek == key)
            {
                *existing = val.to_string();
            } else {
                data.preserved_namespaces
                    .push((key.to_string(), val.to_string()));
            }
        }
    };

    let is_parent_rdf_description = |stack: &[(Option<String>, String)]| -> bool {
        stack
            .last()
            .is_some_and(|(ns, local)| ns.as_deref() == Some(NS_RDF) && local == "Description")
    };

    let record_unknown_empty_elem = |e: &BytesStart<'_>, data: &mut XmpData| {
        let mut w = Writer::new(Cursor::new(Vec::with_capacity(128)));
        if w.write_event(Event::Empty(e.borrow())).is_ok() {
            if let Ok(s) = String::from_utf8(w.into_inner().into_inner()) {
                data.preserved_elements.push(s);
            }
        }
    };

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                // Capture xmlns declarations even on ancestor elements (x:xmpmeta, rdf:RDF)
                for attr in e.attributes().flatten() {
                    if let (Ok(k), Ok(v)) = (
                        std::str::from_utf8(attr.key.as_ref()),
                        attr.unescape_value(),
                    ) {
                        record_namespace_decl(k, v.as_ref(), &mut data);
                    }
                }

                if unknown_capture_depth > 0 {
                    if let Some(w) = unknown_writer.as_mut() {
                        let _ = w.write_event(Event::Start(e.borrow()));
                    }
                    unknown_capture_depth += 1;
                    continue;
                }

                let (ns_res, local_name) = reader.resolve_element(e.name());
                let ns_str = match ns_res {
                    ResolveResult::Bound(ns) => {
                        std::str::from_utf8(ns.as_ref()).ok().map(str::to_string)
                    }
                    _ => None,
                };
                let local = std::str::from_utf8(local_name.as_ref())
                    .unwrap_or("")
                    .to_string();

                let is_desc = ns_str.as_deref() == Some(NS_RDF) && local == "Description";
                let parent_is_desc = is_parent_rdf_description(&stack);

                // If direct child of <rdf:Description> and NOT one of our managed properties, capture full XML subtree!
                if parent_is_desc && !is_managed_property(ns_str.as_deref(), &local) {
                    let mut w = Writer::new(Cursor::new(Vec::with_capacity(256)));
                    let _ = w.write_event(Event::Start(e.borrow()));
                    unknown_writer = Some(w);
                    unknown_capture_depth = 1;
                    continue;
                }

                // Parse RDF shorthand attributes on <rdf:Description ...> (and preserve unknown ones!)
                for attr in e.attributes().flatten() {
                    let raw_key = std::str::from_utf8(attr.key.as_ref()).unwrap_or("");
                    if raw_key == "xmlns" || raw_key.starts_with("xmlns:") {
                        continue;
                    }
                    let (attr_ns_res, attr_local_name) = reader.resolve_attribute(attr.key);
                    let attr_ns_owned = match attr_ns_res {
                        ResolveResult::Bound(ns) => {
                            std::str::from_utf8(ns.as_ref()).ok().map(str::to_string)
                        }
                        _ => None,
                    };
                    let attr_ns = attr_ns_owned.as_deref();
                    let attr_local = std::str::from_utf8(attr_local_name.as_ref()).unwrap_or("");
                    if let Ok(val) = attr.unescape_value() {
                        if let Some(prop) = classify_simple(attr_ns, attr_local) {
                            apply_simple(prop, val.as_ref(), &mut data, &mut raw_alt, &mut raw_alt_ref);
                        } else if attr_ns == Some(NS_DC) && attr_local == "title" {
                            apply_simple(
                                SimpleProp::Title,
                                val.as_ref(),
                                &mut data,
                                &mut raw_alt,
                                &mut raw_alt_ref,
                            );
                        } else if attr_ns == Some(NS_DC) && attr_local == "description" {
                            apply_simple(
                                SimpleProp::Description,
                                val.as_ref(),
                                &mut data,
                                &mut raw_alt,
                                &mut raw_alt_ref,
                            );
                        } else if attr_ns == Some(NS_GEOSETTTER) && attr_local == "ForeignKeys" {
                            for part in val.split([';', ',']) {
                                let t = part.trim();
                                if !t.is_empty()
                                    && !data.editorial.foreign_keys.iter().any(|k| k == t)
                                {
                                    data.editorial.foreign_keys.push(t.to_string());
                                }
                            }
                        } else if is_desc
                            && !(attr_ns == Some(NS_RDF) && attr_local == "about")
                            && !raw_key.is_empty()
                        {
                            if let Some((_, existing)) = data
                                .preserved_attrs
                                .iter_mut()
                                .find(|(ek, _)| ek == raw_key)
                            {
                                *existing = val.into_owned();
                            } else {
                                data.preserved_attrs
                                    .push((raw_key.to_string(), val.into_owned()));
                            }
                        }
                    }
                }

                let ns_ref = ns_str.as_deref();
                if ns_ref == Some(NS_RDF) && local == "li" {
                    in_li = true;
                    text_buf.clear();
                } else if ns_ref == Some(NS_DC) && local == "subject" {
                    active_prop = PropContext::Bag(BagProp::Keywords);
                } else if ns_ref == Some(NS_GEOSETTTER) && local == "ForeignKeys" {
                    active_prop = PropContext::Bag(BagProp::ForeignKeys);
                    text_buf.clear();
                } else if ns_ref == Some(NS_DC) && local == "title" {
                    active_prop = PropContext::Alt(AltProp::Title);
                    text_buf.clear();
                } else if ns_ref == Some(NS_DC) && local == "description" {
                    active_prop = PropContext::Alt(AltProp::Description);
                    text_buf.clear();
                } else if let Some(prop) = classify_simple(ns_ref, &local) {
                    active_prop = PropContext::Simple(prop);
                    text_buf.clear();
                }
                stack.push((ns_str, local));
            }
            Ok(Event::Empty(e)) => {
                for attr in e.attributes().flatten() {
                    if let (Ok(k), Ok(v)) = (
                        std::str::from_utf8(attr.key.as_ref()),
                        attr.unescape_value(),
                    ) {
                        record_namespace_decl(k, v.as_ref(), &mut data);
                    }
                }

                if unknown_capture_depth > 0 {
                    if let Some(w) = unknown_writer.as_mut() {
                        let _ = w.write_event(Event::Empty(e.borrow()));
                    }
                    continue;
                }

                let (ns_res, local_name) = reader.resolve_element(e.name());
                let ns_str = match ns_res {
                    ResolveResult::Bound(ns) => {
                        std::str::from_utf8(ns.as_ref()).ok().map(str::to_string)
                    }
                    _ => None,
                };
                let local = std::str::from_utf8(local_name.as_ref())
                    .unwrap_or("")
                    .to_string();

                let is_desc = ns_str.as_deref() == Some(NS_RDF) && local == "Description";
                let parent_is_desc = is_parent_rdf_description(&stack);

                if parent_is_desc && !is_managed_property(ns_str.as_deref(), &local) {
                    record_unknown_empty_elem(&e, &mut data);
                    continue;
                }

                for attr in e.attributes().flatten() {
                    let raw_key = std::str::from_utf8(attr.key.as_ref()).unwrap_or("");
                    if raw_key == "xmlns" || raw_key.starts_with("xmlns:") {
                        continue;
                    }
                    let (attr_ns_res, attr_local_name) = reader.resolve_attribute(attr.key);
                    let attr_ns_owned = match attr_ns_res {
                        ResolveResult::Bound(ns) => {
                            std::str::from_utf8(ns.as_ref()).ok().map(str::to_string)
                        }
                        _ => None,
                    };
                    let attr_ns = attr_ns_owned.as_deref();
                    let attr_local = std::str::from_utf8(attr_local_name.as_ref()).unwrap_or("");
                    if let Ok(val) = attr.unescape_value() {
                        if let Some(prop) = classify_simple(attr_ns, attr_local) {
                            apply_simple(prop, val.as_ref(), &mut data, &mut raw_alt, &mut raw_alt_ref);
                        } else if attr_ns == Some(NS_DC) && attr_local == "title" {
                            apply_simple(
                                SimpleProp::Title,
                                val.as_ref(),
                                &mut data,
                                &mut raw_alt,
                                &mut raw_alt_ref,
                            );
                        } else if attr_ns == Some(NS_DC) && attr_local == "description" {
                            apply_simple(
                                SimpleProp::Description,
                                val.as_ref(),
                                &mut data,
                                &mut raw_alt,
                                &mut raw_alt_ref,
                            );
                        } else if attr_ns == Some(NS_GEOSETTTER) && attr_local == "ForeignKeys" {
                            for part in val.split([';', ',']) {
                                let t = part.trim();
                                if !t.is_empty()
                                    && !data.editorial.foreign_keys.iter().any(|k| k == t)
                                {
                                    data.editorial.foreign_keys.push(t.to_string());
                                }
                            }
                        } else if is_desc
                            && !(attr_ns == Some(NS_RDF) && attr_local == "about")
                            && !raw_key.is_empty()
                        {
                            if let Some((_, existing)) = data
                                .preserved_attrs
                                .iter_mut()
                                .find(|(ek, _)| ek == raw_key)
                            {
                                *existing = val.into_owned();
                            } else {
                                data.preserved_attrs
                                    .push((raw_key.to_string(), val.into_owned()));
                            }
                        }
                    }
                }
            }
            Ok(Event::Text(e)) => {
                if unknown_capture_depth > 0 {
                    if let Some(w) = unknown_writer.as_mut() {
                        let _ = w.write_event(Event::Text(e.borrow()));
                    }
                    continue;
                }
                if let Ok(t) = e.unescape() {
                    if in_li
                        || matches!(
                            active_prop,
                            PropContext::Simple(_) | PropContext::Bag(_) | PropContext::Alt(_)
                        )
                    {
                        text_buf.push_str(&t);
                    }
                }
            }
            Ok(Event::CData(e)) => {
                if unknown_capture_depth > 0 {
                    if let Some(w) = unknown_writer.as_mut() {
                        let _ = w.write_event(Event::CData(e.borrow()));
                    }
                    continue;
                }
                if let Ok(t) = std::str::from_utf8(e.as_ref()) {
                    if in_li
                        || matches!(
                            active_prop,
                            PropContext::Simple(_) | PropContext::Bag(_) | PropContext::Alt(_)
                        )
                    {
                        text_buf.push_str(t);
                    }
                }
            }
            Ok(Event::End(e)) => {
                if unknown_capture_depth > 0 {
                    if let Some(w) = unknown_writer.as_mut() {
                        let _ = w.write_event(Event::End(e.borrow()));
                    }
                    unknown_capture_depth -= 1;
                    if unknown_capture_depth == 0 {
                        if let Some(w) = unknown_writer.take() {
                            if let Ok(raw_elem) = String::from_utf8(w.into_inner().into_inner()) {
                                data.preserved_elements.push(raw_elem);
                            }
                        }
                    }
                    continue;
                }

                if let Some((ns, local)) = stack.pop() {
                    let ns_ref = ns.as_deref();
                    if ns_ref == Some(NS_RDF) && local == "li" {
                        let trimmed = text_buf.trim().to_string();
                        if !trimmed.is_empty() {
                            match active_prop {
                                PropContext::Bag(BagProp::Keywords) => {
                                    if !data.editorial.keywords.iter().any(|k| k == &trimmed) {
                                        data.editorial.keywords.push(trimmed);
                                    }
                                }
                                PropContext::Bag(BagProp::ForeignKeys) => {
                                    if !data.editorial.foreign_keys.iter().any(|k| k == &trimmed) {
                                        data.editorial.foreign_keys.push(trimmed);
                                    }
                                }
                                PropContext::Alt(AltProp::Title)
                                    if data.editorial.title.is_none() =>
                                {
                                    data.editorial.title = Some(trimmed);
                                }
                                PropContext::Alt(AltProp::Description)
                                    if data.editorial.caption.is_none() =>
                                {
                                    data.editorial.caption = Some(trimmed);
                                }
                                _ => {}
                            }
                        }
                        in_li = false;
                        text_buf.clear();
                    } else if let PropContext::Simple(prop) = active_prop {
                        if classify_simple(ns_ref, &local) == Some(prop) {
                            apply_simple(
                                prop,
                                &text_buf,
                                &mut data,
                                &mut raw_alt,
                                &mut raw_alt_ref,
                            );
                            active_prop = PropContext::None;
                            text_buf.clear();
                        }
                    } else if (ns_ref == Some(NS_DC)
                        && (local == "subject" || local == "title" || local == "description"))
                        || (ns_ref == Some(NS_GEOSETTTER) && local == "ForeignKeys")
                    {
                        let trimmed = text_buf.trim();
                        if !trimmed.is_empty() {
                            match active_prop {
                                PropContext::Bag(BagProp::ForeignKeys)
                                    if data.editorial.foreign_keys.is_empty() =>
                                {
                                    data.editorial.foreign_keys.push(trimmed.to_string());
                                }
                                PropContext::Alt(AltProp::Title)
                                    if data.editorial.title.is_none() =>
                                {
                                    data.editorial.title = Some(trimmed.to_string());
                                }
                                PropContext::Alt(AltProp::Description)
                                    if data.editorial.caption.is_none() =>
                                {
                                    data.editorial.caption = Some(trimmed.to_string());
                                }
                                _ => {}
                            }
                        }
                        active_prop = PropContext::None;
                        text_buf.clear();
                    }
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => {
                return Err(GrsError::MalformedMetadata {
                    path: "<xmp>".into(),
                    reason: format!("XML parse error at byte {}: {e}", reader.error_position()),
                });
            }
            _ => {}
        }
    }

    if let Some(alt) = raw_alt {
        let signed = match raw_alt_ref {
            Some(1) => -alt.abs(),
            _ => alt,
        };
        data.altitude_m = Some(signed);
    }

    Ok(data)
}

/// Serialize `XmpData` into a standards-compliant UTF-8 XMP packet (`<?xpacket?>`)
/// with `padding_bytes` of whitespace padding before `<?xpacket end="w"?>`,
/// preserving all unknown namespaces, `<rdf:Description>` attributes, and child elements.
pub fn serialize_xmp(data: &XmpData, padding_bytes: usize) -> GrsResult<Vec<u8>> {
    let mut buf = Vec::with_capacity(1024 + padding_bytes);
    buf.extend_from_slice(
        "<?xpacket begin=\"\u{feff}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n".as_bytes(),
    );

    let mut xml_body = Cursor::new(Vec::with_capacity(1024));
    {
        let mut w = Writer::new_with_indent(&mut xml_body, b' ', 2);

        let mut xmpmeta = BytesStart::new("x:xmpmeta");
        xmpmeta.push_attribute(("xmlns:x", "adobe:ns:meta/"));
        xmpmeta.push_attribute(("x:xmptk", "GeoRustSetter 0.1"));
        w.write_event(Event::Start(xmpmeta))
            .map_err(|e| GrsError::Other(e.to_string()))?;

        let mut rdf = BytesStart::new("rdf:RDF");
        rdf.push_attribute(("xmlns:rdf", NS_RDF));
        w.write_event(Event::Start(rdf))
            .map_err(|e| GrsError::Other(e.to_string()))?;

        let mut desc = BytesStart::new("rdf:Description");
        desc.push_attribute(("rdf:about", ""));
        for &(k, v) in BUILTIN_DESC_XMLNS {
            desc.push_attribute((k, v));
        }
        // Emit preserved unknown namespace declarations (e.g. xmlns:crs, xmlns:lr, xmlns:xmpMM)
        for (k, v) in &data.preserved_namespaces {
            if !is_builtin_xmlns_decl(k, v) {
                desc.push_attribute((k.as_str(), v.as_str()));
            }
        }

        // Emit preserved unknown attributes (e.g. crs:Exposure2012, xmp:Label)
        for (k, v) in &data.preserved_attrs {
            desc.push_attribute((k.as_str(), v.as_str()));
        }

        if let Some(lat) = data.lat {
            let s = format_xmp_coordinate(lat, true);
            desc.push_attribute(("exif:GPSLatitude", s.as_str()));
        }
        if let Some(lon) = data.lon {
            let s = format_xmp_coordinate(lon, false);
            desc.push_attribute(("exif:GPSLongitude", s.as_str()));
        }
        if let Some(alt) = data.altitude_m {
            let alt_str = format_xmp_rational(alt.abs(), 1000);
            let ref_str = if alt < 0.0 { "1" } else { "0" };
            desc.push_attribute(("exif:GPSAltitude", alt_str.as_str()));
            desc.push_attribute(("exif:GPSAltitudeRef", ref_str));
        }
        if let Some(dir) = data.heading_deg {
            let norm = dir.rem_euclid(360.0);
            let dir_str = format_xmp_rational(norm, 100);
            let ref_str = data
                .heading_ref
                .unwrap_or(HeadingRef::TrueNorth)
                .as_exif_str();
            desc.push_attribute(("exif:GPSImgDirection", dir_str.as_str()));
            desc.push_attribute(("exif:GPSImgDirectionRef", ref_str));
        }
        if let Some(dlat) = data.dest_lat {
            let s = format_xmp_coordinate(dlat, true);
            desc.push_attribute(("exif:GPSDestLatitude", s.as_str()));
        }
        if let Some(dlon) = data.dest_lon {
            let s = format_xmp_coordinate(dlon, false);
            desc.push_attribute(("exif:GPSDestLongitude", s.as_str()));
        }
        if let Some(ts) = &data.gps_timestamp_utc {
            if !ts.is_empty() {
                desc.push_attribute(("exif:GPSTimeStamp", ts.as_str()));
            }
        }
        if let Some(city) = &data.location.city {
            desc.push_attribute(("photoshop:City", city.as_str()));
        }
        if let Some(state) = &data.location.state {
            desc.push_attribute(("photoshop:State", state.as_str()));
        }
        if let Some(country) = &data.location.country {
            desc.push_attribute(("photoshop:Country", country.as_str()));
        }
        if let Some(dc) = &data.date_created {
            desc.push_attribute(("photoshop:DateCreated", dc.as_str()));
        }
        if let Some(subloc) = &data.location.sublocation {
            desc.push_attribute(("Iptc4xmpCore:Location", subloc.as_str()));
        }
        if let Some(cc) = &data.location.country_code {
            desc.push_attribute(("Iptc4xmpCore:CountryCode", cc.as_str()));
        }
        if let Some(rating) = data.editorial.rating {
            let r = rating.to_string();
            desc.push_attribute(("xmp:Rating", r.as_str()));
        }

        let has_children = data.editorial.title.is_some()
            || data.editorial.caption.is_some()
            || !data.editorial.keywords.is_empty()
            || !data.editorial.foreign_keys.is_empty()
            || !data.preserved_elements.is_empty();

        if !has_children {
            w.write_event(Event::Empty(desc))
                .map_err(|e| GrsError::Other(e.to_string()))?;
        } else {
            w.write_event(Event::Start(desc))
                .map_err(|e| GrsError::Other(e.to_string()))?;

            if let Some(title) = &data.editorial.title {
                write_rdf_alt(&mut w, "dc:title", title)?;
            }
            if let Some(caption) = &data.editorial.caption {
                write_rdf_alt(&mut w, "dc:description", caption)?;
            }
            if !data.editorial.keywords.is_empty() {
                write_rdf_bag(&mut w, "dc:subject", &data.editorial.keywords)?;
            }
            if !data.editorial.foreign_keys.is_empty() {
                write_rdf_bag(&mut w, "geosetter:ForeignKeys", &data.editorial.foreign_keys)?;
            }

            // Re-emit preserved unknown child elements cleanly through quick-xml Writer
            for raw_elem in &data.preserved_elements {
                write_preserved_xml_fragment(&mut w, raw_elem)?;
            }

            w.write_event(Event::End(BytesEnd::new("rdf:Description")))
                .map_err(|e| GrsError::Other(e.to_string()))?;
        }

        w.write_event(Event::End(BytesEnd::new("rdf:RDF")))
            .map_err(|e| GrsError::Other(e.to_string()))?;
        w.write_event(Event::End(BytesEnd::new("x:xmpmeta")))
            .map_err(|e| GrsError::Other(e.to_string()))?;
    }

    buf.extend_from_slice(&xml_body.into_inner());
    buf.push(b'\n');

    if padding_bytes > 0 {
        let mut remaining = padding_bytes;
        while remaining >= 100 {
            buf.extend_from_slice(&[b' '; 99]);
            buf.push(b'\n');
            remaining -= 100;
        }
        if remaining > 1 {
            buf.resize(buf.len() + remaining - 1, b' ');
            buf.push(b'\n');
        } else if remaining == 1 {
            buf.push(b' ');
        }
    }

    buf.extend_from_slice(b"<?xpacket end=\"w\"?>");
    Ok(buf)
}

fn write_preserved_xml_fragment<W: Write>(w: &mut Writer<W>, xml: &str) -> GrsResult<()> {
    let mut sub_reader = Reader::from_str(xml);
    sub_reader.config_mut().trim_text(true);
    loop {
        match sub_reader.read_event() {
            Ok(Event::Eof) => break,
            Ok(ev) => {
                w.write_event(ev)
                    .map_err(|e| GrsError::Other(e.to_string()))?;
            }
            Err(_) => break,
        }
    }
    Ok(())
}

/// Serialize an XMP packet padded to `exact_len` bytes, returning `Ok(None)` if
/// the unpadded packet already exceeds `exact_len`.
pub fn serialize_xmp_exact_len(data: &XmpData, exact_len: usize) -> GrsResult<Option<Vec<u8>>> {
    let base = serialize_xmp(data, 0)?;
    if base.len() > exact_len {
        return Ok(None);
    }
    let pad = exact_len - base.len();
    let padded = serialize_xmp(data, pad)?;
    debug_assert_eq!(padded.len(), exact_len);
    Ok(Some(padded))
}

/// Read and parse a standalone `<stem>.xmp` sidecar file.
pub fn read_xmp_sidecar(path: &Path) -> GrsResult<XmpData> {
    let bytes = std::fs::read(path).map_err(|source| GrsError::Io {
        path: path.display().to_string(),
        source,
    })?;
    parse_xmp(&bytes).map_err(|e| match e {
        GrsError::MalformedMetadata { reason, .. } => GrsError::MalformedMetadata {
            path: path.display().to_string(),
            reason,
        },
        other => other,
    })
}

/// Atomically write a standalone `<stem>.xmp` sidecar file via temp file + rename,
/// preserving existing `CreationTime` and `LastWriteTime` when overwriting an existing sidecar.
pub fn write_xmp_sidecar(path: &Path, data: &XmpData) -> GrsResult<u64> {
    write_xmp_sidecar_with_policy(path, data, true, true)
}

/// Atomically write a standalone `<stem>.xmp` sidecar file with explicit timestamp preservation flags.
pub fn write_xmp_sidecar_with_policy(
    path: &Path,
    data: &XmpData,
    preserve_ctime: bool,
    preserve_mtime: bool,
) -> GrsResult<u64> {
    let orig_timestamps = crate::timestamps::FileTimestamps::from_path(path);
    let xml = serialize_xmp(data, 0)?;
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    if !parent.as_os_str().is_empty() && !parent.exists() {
        std::fs::create_dir_all(parent).map_err(|source| GrsError::Io {
            path: parent.display().to_string(),
            source,
        })?;
    }
    let mut tmp = tempfile::NamedTempFile::new_in(parent).map_err(|source| GrsError::Io {
        path: path.display().to_string(),
        source,
    })?;
    tmp.write_all(&xml).map_err(|source| GrsError::Io {
        path: path.display().to_string(),
        source,
    })?;
    tmp.flush().map_err(|source| GrsError::Io {
        path: path.display().to_string(),
        source,
    })?;
    if let Some(ts) = orig_timestamps {
        let _ = ts.apply_to_file(tmp.as_file(), preserve_ctime, preserve_mtime);
    }
    let mut pending_tmp = Some(tmp);
    crate::timestamps::retry_on_sharing_violation(|| {
        let t = pending_tmp.take().expect("tmp present");
        match t.persist(path) {
            Ok(_) => Ok(()),
            Err(e) => {
                let err = e.error;
                pending_tmp = Some(e.file);
                Err(err)
            }
        }
    })
    .map_err(|source| GrsError::Io {
        path: path.display().to_string(),
        source,
    })?;
    Ok(xml.len() as u64)
}

fn write_rdf_alt<W: Write>(w: &mut Writer<W>, elem: &str, value: &str) -> GrsResult<()> {
    w.write_event(Event::Start(BytesStart::new(elem)))
        .map_err(|e| GrsError::Other(e.to_string()))?;
    w.write_event(Event::Start(BytesStart::new("rdf:Alt")))
        .map_err(|e| GrsError::Other(e.to_string()))?;
    let mut li = BytesStart::new("rdf:li");
    li.push_attribute(("xml:lang", "x-default"));
    w.write_event(Event::Start(li))
        .map_err(|e| GrsError::Other(e.to_string()))?;
    w.write_event(Event::Text(BytesText::new(value)))
        .map_err(|e| GrsError::Other(e.to_string()))?;
    w.write_event(Event::End(BytesEnd::new("rdf:li")))
        .map_err(|e| GrsError::Other(e.to_string()))?;
    w.write_event(Event::End(BytesEnd::new("rdf:Alt")))
        .map_err(|e| GrsError::Other(e.to_string()))?;
    w.write_event(Event::End(BytesEnd::new(elem)))
        .map_err(|e| GrsError::Other(e.to_string()))?;
    Ok(())
}

fn write_rdf_bag<W: Write>(w: &mut Writer<W>, elem: &str, values: &[String]) -> GrsResult<()> {
    w.write_event(Event::Start(BytesStart::new(elem)))
        .map_err(|e| GrsError::Other(e.to_string()))?;
    w.write_event(Event::Start(BytesStart::new("rdf:Bag")))
        .map_err(|e| GrsError::Other(e.to_string()))?;
    for v in values {
        w.write_event(Event::Start(BytesStart::new("rdf:li")))
            .map_err(|e| GrsError::Other(e.to_string()))?;
        w.write_event(Event::Text(BytesText::new(v)))
            .map_err(|e| GrsError::Other(e.to_string()))?;
        w.write_event(Event::End(BytesEnd::new("rdf:li")))
            .map_err(|e| GrsError::Other(e.to_string()))?;
    }
    w.write_event(Event::End(BytesEnd::new("rdf:Bag")))
        .map_err(|e| GrsError::Other(e.to_string()))?;
    w.write_event(Event::End(BytesEnd::new(elem)))
        .map_err(|e| GrsError::Other(e.to_string()))?;
    Ok(())
}

/// Format decimal degrees as Adobe XMP `GPSCoordinate` (`DDD,MM.mmmmmm[N|S|E|W]`).
pub fn format_xmp_coordinate(decimal_deg: f64, is_lat: bool) -> String {
    let hemi = if is_lat {
        if decimal_deg < 0.0 {
            'S'
        } else {
            'N'
        }
    } else if decimal_deg < 0.0 {
        'W'
    } else {
        'E'
    };
    let abs = decimal_deg.abs();
    let mut deg = abs.floor() as u32;
    let mut mins_micro = ((abs - deg as f64) * 60.0 * 1_000_000.0).round() as u64;
    if mins_micro >= 60_000_000 {
        mins_micro -= 60_000_000;
        deg += 1;
    }
    let mins_whole = mins_micro / 1_000_000;
    let mins_frac = mins_micro % 1_000_000;
    format!("{deg},{mins_whole}.{mins_frac:06}{hemi}")
}

/// Parse XMP `GPSCoordinate` (`DD,MM.mmmmN`, `DD,MM,SS.ssS`, or decimal `"-33.8688"`).
pub fn parse_xmp_coordinate(raw: &str, is_lat: bool) -> Option<f64> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }

    let last = s.chars().last()?;
    let (body, hemi_sign) = match last.to_ascii_uppercase() {
        'N' if is_lat => (&s[..s.len() - 1], Some(1.0)),
        'S' if is_lat => (&s[..s.len() - 1], Some(-1.0)),
        'E' if !is_lat => (&s[..s.len() - 1], Some(1.0)),
        'W' if !is_lat => (&s[..s.len() - 1], Some(-1.0)),
        _ => (s, None),
    };

    let parts: Vec<&str> = body
        .trim()
        .split([',', ' '])
        .filter(|p| !p.is_empty())
        .collect();

    let val = match parts.as_slice() {
        [d] => d.parse::<f64>().ok()?,
        [d, m] => {
            let deg = d.parse::<f64>().ok()?;
            let min = m.parse::<f64>().ok()?;
            let sign = if deg < 0.0 { -1.0 } else { 1.0 };
            sign * (deg.abs() + min / 60.0)
        }
        [d, m, sec] => {
            let deg = d.parse::<f64>().ok()?;
            let min = m.parse::<f64>().ok()?;
            let s_val = sec.parse::<f64>().ok()?;
            let sign = if deg < 0.0 { -1.0 } else { 1.0 };
            sign * (deg.abs() + min / 60.0 + s_val / 3600.0)
        }
        _ => return None,
    };

    let signed = match hemi_sign {
        Some(sign) => val.abs() * sign,
        None => val,
    };

    let limit = if is_lat { 90.0 } else { 180.0 };
    if signed.is_finite() && signed.abs() <= limit {
        Some(signed)
    } else {
        None
    }
}

fn gcd_u64(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        let t = b;
        b = a % b;
        a = t;
    }
    a.max(1)
}

fn format_xmp_rational(value: f64, scale: u64) -> String {
    let num = (value.abs() * scale as f64).round() as u64;
    let g = gcd_u64(num, scale);
    format!("{}/{}", num / g, scale / g)
}

fn parse_xmp_rational_or_float(raw: &str) -> Option<f64> {
    let trimmed = raw.trim();
    if let Some((num, den)) = trimmed.split_once('/') {
        let n = num.trim().parse::<f64>().ok()?;
        let d = den.trim().parse::<f64>().ok()?;
        if d == 0.0 {
            return None;
        }
        let v = n / d;
        v.is_finite().then_some(v)
    } else {
        let v = trimmed.parse::<f64>().ok()?;
        v.is_finite().then_some(v)
    }
}

pub(crate) fn exif_or_iso_to_xmp_date(dt: &str, tz: Option<&str>) -> String {
    let t = dt.trim();
    if t.len() >= 19 && t.as_bytes().get(4) == Some(&b':') && t.as_bytes().get(7) == Some(&b':') {
        let base = format!("{}-{}-{}T{}", &t[0..4], &t[5..7], &t[8..10], &t[11..19]);
        if let Some(tz_str) = tz {
            format!("{base}{tz_str}")
        } else {
            base
        }
    } else {
        t.to_string()
    }
}

fn shift_xmp_date(dt: &str, shift_secs: i64) -> Option<String> {
    let trimmed = dt.trim();
    if let Ok(parsed) = chrono::DateTime::parse_from_rfc3339(trimmed) {
        let shifted = parsed + chrono::Duration::seconds(shift_secs);
        return Some(shifted.to_rfc3339_opts(chrono::SecondsFormat::Secs, false));
    }
    if let Ok(naive) = chrono::NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%dT%H:%M:%S") {
        let shifted = naive + chrono::Duration::seconds(shift_secs);
        return Some(shifted.format("%Y-%m-%dT%H:%M:%S").to_string());
    }
    if let Ok(naive) = chrono::NaiveDateTime::parse_from_str(trimmed, "%Y:%m:%d %H:%M:%S") {
        let shifted = naive + chrono::Duration::seconds(shift_secs);
        return Some(shifted.format("%Y-%m-%dT%H:%M:%S").to_string());
    }
    None
}

fn replace_xmp_tz(dt: &str, new_tz: Option<&str>) -> String {
    let trimmed = dt.trim();
    let core = if trimmed.len() >= 19 {
        &trimmed[..19]
    } else {
        trimmed
    };
    match new_tz {
        Some(tz) if !tz.is_empty() => format!("{core}{tz}"),
        _ => core.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xmp_roundtrip_all_fields_including_geosetter_foreign_keys() {
        let orig = XmpData {
            lat: Some(-33.8688),
            lon: Some(-151.2093),
            altitude_m: Some(-42.5),
            heading_deg: Some(247.5),
            heading_ref: Some(HeadingRef::TrueNorth),
            dest_lat: Some(-33.8568),
            dest_lon: Some(-151.2153),
            gps_timestamp_utc: Some("2025-07-15T10:20:30Z".into()),
            location: LocationInfo {
                sublocation: Some("Circular Quay".into()),
                city: Some("Sydney".into()),
                state: Some("New South Wales".into()),
                country: Some("Australia".into()),
                country_code: Some("AU".into()),
            },
            editorial: EditorialInfo {
                title: Some("Harbour Sunset & Bridge".into()),
                caption: Some("Тестовое описание <with> \"quotes\" & UTF-8".into()),
                keywords: vec!["sydney".into(), "harbour".into(), "закат".into()],
                rating: Some(5),
                foreign_keys: vec!["geonames:2147714".into(), "osm:relation/5750005".into()],
            },
            date_created: Some("2025-07-15T20:20:30+10:00".into()),
            ..Default::default()
        };

        let bytes = serialize_xmp(&orig, DEFAULT_EMBEDDED_XMP_PADDING).unwrap();
        assert!(bytes.len() > DEFAULT_EMBEDDED_XMP_PADDING);
        let parsed = parse_xmp(&bytes).unwrap();

        assert!((parsed.lat.unwrap() - (-33.8688)).abs() < 1e-6);
        assert!((parsed.lon.unwrap() - (-151.2093)).abs() < 1e-6);
        assert!((parsed.altitude_m.unwrap() - (-42.5)).abs() < 1e-3);
        assert!((parsed.heading_deg.unwrap() - 247.5).abs() < 1e-2);
        assert_eq!(parsed.heading_ref, Some(HeadingRef::TrueNorth));
        assert!((parsed.dest_lat.unwrap() - (-33.8568)).abs() < 1e-6);
        assert!((parsed.dest_lon.unwrap() - (-151.2153)).abs() < 1e-6);
        assert_eq!(parsed.location, orig.location);
        assert_eq!(parsed.editorial, orig.editorial);
        assert_eq!(parsed.date_created, orig.date_created);
    }

    #[test]
    fn xmp_preserves_lightroom_crs_and_dc_creator_on_roundtrip() {
        let lr_xmp = br#"<?xpacket begin="" id="W5M0MpCehiHzreSzNTczkc9d"?>
<x:xmpmeta xmlns:x="adobe:ns:meta/" x:xmptk="Adobe XMP Core 7.0">
  <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
    <rdf:Description rdf:about=""
      xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
      xmlns:dc="http://purl.org/dc/elements/1.1/"
      xmlns:lr="http://ns.adobe.com/lightroom/1.0/"
      xmlns:xmp="http://ns.adobe.com/xap/1.0/"
      xmlns:xmpMM="http://ns.adobe.com/xap/1.0/mm/"
      crs:Exposure2012="+0.85"
      crs:Contrast2012="+12"
      xmp:Label="Green"
      xmpMM:DocumentID="xmp.did:12345678-abcd">
      <dc:creator>
        <rdf:Seq>
          <rdf:li>Jane Photographer</rdf:li>
        </rdf:Seq>
      </dc:creator>
      <dc:rights>
        <rdf:Alt>
          <rdf:li xml:lang="x-default">Copyright 2025 Jane</rdf:li>
        </rdf:Alt>
      </dc:rights>
      <lr:hierarchicalSubject>
        <rdf:Bag>
          <rdf:li>Travel|Europe|Alps</rdf:li>
        </rdf:Bag>
      </lr:hierarchicalSubject>
    </rdf:Description>
  </rdf:RDF>
</x:xmpmeta>
<?xpacket end="w"?>"#;

        let mut parsed = parse_xmp(lr_xmp).unwrap();
        parsed
            .apply_patch(
                &MetadataPatch {
                    lat: FieldPatch::Set(46.5197),
                    lon: FieldPatch::Set(6.6323),
                    city: FieldPatch::Set("Lausanne".into()),
                    foreign_keys_replace: Some(vec!["geonames:2659994".into()]),
                    ..Default::default()
                },
                false,
            )
            .unwrap();

        let out_bytes = serialize_xmp(&parsed, 0).unwrap();
        let out_str = std::str::from_utf8(&out_bytes).unwrap();

        assert!(out_str.contains("xmlns:crs=\"http://ns.adobe.com/camera-raw-settings/1.0/\""));
        assert!(out_str.contains("crs:Exposure2012=\"+0.85\""));
        assert!(out_str.contains("crs:Contrast2012=\"+12\""));
        assert!(out_str.contains("xmp:Label=\"Green\""));
        assert!(out_str.contains("xmpMM:DocumentID=\"xmp.did:12345678-abcd\""));
        assert!(out_str.contains("<dc:creator>"));
        assert!(out_str.contains("Jane Photographer"));
        assert!(out_str.contains("<dc:rights>"));
        assert!(out_str.contains("Copyright 2025 Jane"));
        assert!(out_str.contains("<lr:hierarchicalSubject>"));
        assert!(out_str.contains("Travel|Europe|Alps"));

        // Second round-trip confirms everything parses back cleanly with zero duplication
        let reparsed = parse_xmp(&out_bytes).unwrap();
        assert!((reparsed.lat.unwrap() - 46.5197).abs() < 1e-5);
        assert_eq!(reparsed.location.city.as_deref(), Some("Lausanne"));
        assert_eq!(reparsed.editorial.foreign_keys, vec!["geonames:2659994"]);
        assert!(reparsed
            .preserved_attrs
            .iter()
            .any(|(k, v)| k == "crs:Exposure2012" && v == "+0.85"));
        assert_eq!(reparsed.preserved_elements.len(), 3);
    }

    #[test]
    fn xmp_exact_len_padding_fits() {
        let data = XmpData {
            lat: Some(55.7558),
            lon: Some(37.6173),
            ..Default::default()
        };
        let target_len = 4096;
        let padded = serialize_xmp_exact_len(&data, target_len)
            .unwrap()
            .expect("should fit in 4096 bytes");
        assert_eq!(padded.len(), target_len);
        let reparsed = parse_xmp(&padded).unwrap();
        assert!((reparsed.lat.unwrap() - 55.7558).abs() < 1e-6);
    }

    #[test]
    fn xmp_sidecar_atomic_write_and_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("снимок 1.xmp");
        let data = XmpData {
            lat: Some(48.8566),
            lon: Some(2.3522),
            editorial: EditorialInfo {
                foreign_keys: vec!["fk-1".into(), "fk-2".into()],
                ..Default::default()
            },
            ..Default::default()
        };
        let written = write_xmp_sidecar(&path, &data).unwrap();
        assert!(written > 100);
        let read_back = read_xmp_sidecar(&path).unwrap();
        assert_eq!(read_back.editorial.foreign_keys, vec!["fk-1", "fk-2"]);
    }
}
