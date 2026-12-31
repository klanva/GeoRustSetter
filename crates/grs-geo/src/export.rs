//! Exporters for GPX 1.1, KML 2.2, and GeoSetter-compatible RFC 4180 CSV (`-coordFormat %.6f`).

use std::io::Write;

use chrono::{TimeZone, Utc};
use grs_core::{GrsError, GrsResult, PhotoRecord};

use crate::tracks::Track;

/// GeoSetter-compatible CSV column header line.
pub const CSV_HEADER: &str = "SourceFile,FileName,DateTimeOriginal,GPSLatitude,GPSLongitude,GPSAltitude,GPSImgDirection,Sub-location,City,State,Country,CountryCode,Title,Caption,Keywords,Rating";

/// Exports geotagged photos as a valid GPX 1.1 XML document (`<wpt>` per photo, plus optional
/// chronological `<trk>` when `track_name` is `Some`).
///
/// Returns the number of exported geotagged photos.
pub fn export_photos_gpx<W: Write>(
    photos: &[PhotoRecord],
    mut writer: W,
    track_name: Option<&str>,
) -> GrsResult<usize> {
    let io_err = |source: std::io::Error| GrsError::Io {
        path: "gpx_export".to_string(),
        source,
    };

    writeln!(
        writer,
        r#"<?xml version="1.0" encoding="UTF-8"?>"#
    )
    .map_err(io_err)?;
    writeln!(
        writer,
        r#"<gpx version="1.1" creator="GeoRustSetter" xmlns="http://www.topografix.com/GPX/1/1">"#
    )
    .map_err(io_err)?;

    let mut geotagged: Vec<&PhotoRecord> = photos.iter().filter(|p| p.geo.is_some()).collect();
    let count = geotagged.len();

    for photo in &geotagged {
        let geo = photo.geo.as_ref().expect("filtered geo.is_some()");
        writeln!(
            writer,
            r#"  <wpt lat="{:.6}" lon="{:.6}">"#,
            geo.lat, geo.lon
        )
        .map_err(io_err)?;
        if let Some(alt) = geo.altitude_m {
            writeln!(writer, "    <ele>{alt:.2}</ele>").map_err(io_err)?;
        }
        if let Some(ts) = photo_iso_timestamp(photo) {
            writeln!(writer, "    <time>{}</time>", xml_escape(&ts)).map_err(io_err)?;
        }
        writeln!(writer, "    <name>{}</name>", xml_escape(&photo.file_name)).map_err(io_err)?;
        if let Some(desc) = build_photo_description(photo) {
            writeln!(writer, "    <desc>{}</desc>", xml_escape(&desc)).map_err(io_err)?;
        }
        writeln!(writer, "  </wpt>").map_err(io_err)?;
    }

    if let Some(name) = track_name {
        geotagged.sort_by_key(|p| p.taken_at_unix_ms.unwrap_or(i64::MAX));
        if !geotagged.is_empty() {
            writeln!(writer, "  <trk>").map_err(io_err)?;
            writeln!(writer, "    <name>{}</name>", xml_escape(name)).map_err(io_err)?;
            writeln!(writer, "    <trkseg>").map_err(io_err)?;
            for photo in &geotagged {
                let geo = photo.geo.as_ref().expect("filtered geo.is_some()");
                writeln!(
                    writer,
                    r#"      <trkpt lat="{:.6}" lon="{:.6}">"#,
                    geo.lat, geo.lon
                )
                .map_err(io_err)?;
                if let Some(alt) = geo.altitude_m {
                    writeln!(writer, "        <ele>{alt:.2}</ele>").map_err(io_err)?;
                }
                if let Some(ts) = photo_iso_timestamp(photo) {
                    writeln!(writer, "        <time>{}</time>", xml_escape(&ts)).map_err(io_err)?;
                }
                writeln!(writer, "      </trkpt>").map_err(io_err)?;
            }
            writeln!(writer, "    </trkseg>").map_err(io_err)?;
            writeln!(writer, "  </trk>").map_err(io_err)?;
        }
    }

    writeln!(writer, "</gpx>").map_err(io_err)?;
    Ok(count)
}

/// Convenience helper returning GPX 1.1 export as a UTF-8 `String`.
pub fn export_photos_gpx_string(
    photos: &[PhotoRecord],
    track_name: Option<&str>,
) -> GrsResult<String> {
    let mut buf = Vec::with_capacity(photos.len() * 256 + 256);
    export_photos_gpx(photos, &mut buf, track_name)?;
    String::from_utf8(buf).map_err(|e| GrsError::Other(format!("UTF-8 encode error: {e}")))
}

/// Exports a [`Track`] as a valid GPX 1.1 XML document. Returns total points exported.
pub fn export_track_gpx<W: Write>(track: &Track, mut writer: W) -> GrsResult<usize> {
    let io_err = |source: std::io::Error| GrsError::Io {
        path: "gpx_track_export".to_string(),
        source,
    };

    writeln!(writer, r#"<?xml version="1.0" encoding="UTF-8"?>"#).map_err(io_err)?;
    writeln!(
        writer,
        r#"<gpx version="1.1" creator="GeoRustSetter" xmlns="http://www.topografix.com/GPX/1/1">"#
    )
    .map_err(io_err)?;
    writeln!(writer, "  <trk>").map_err(io_err)?;
    writeln!(writer, "    <name>{}</name>", xml_escape(&track.name)).map_err(io_err)?;

    let mut total = 0usize;
    for seg in &track.segments {
        writeln!(writer, "    <trkseg>").map_err(io_err)?;
        for pt in &seg.points {
            writeln!(
                writer,
                r#"      <trkpt lat="{:.6}" lon="{:.6}">"#,
                pt.lat, pt.lon
            )
            .map_err(io_err)?;
            if let Some(ele) = pt.ele {
                writeln!(writer, "        <ele>{ele:.2}</ele>").map_err(io_err)?;
            }
            if let Some(dt) = Utc.timestamp_millis_opt(pt.time_unix_ms).single() {
                writeln!(
                    writer,
                    "        <time>{}</time>",
                    dt.format("%Y-%m-%dT%H:%M:%SZ")
                )
                .map_err(io_err)?;
            }
            writeln!(writer, "      </trkpt>").map_err(io_err)?;
            total += 1;
        }
        writeln!(writer, "    </trkseg>").map_err(io_err)?;
    }

    writeln!(writer, "  </trk>").map_err(io_err)?;
    writeln!(writer, "</gpx>").map_err(io_err)?;
    Ok(total)
}

/// Exports geotagged photos as a valid KML 2.2 XML document (`<Placemark>` per photo).
///
/// Returns the number of exported geotagged photos.
pub fn export_photos_kml<W: Write>(
    photos: &[PhotoRecord],
    mut writer: W,
    doc_name: &str,
) -> GrsResult<usize> {
    let io_err = |source: std::io::Error| GrsError::Io {
        path: "kml_export".to_string(),
        source,
    };

    writeln!(writer, r#"<?xml version="1.0" encoding="UTF-8"?>"#).map_err(io_err)?;
    writeln!(writer, r#"<kml xmlns="http://www.opengis.net/kml/2.2">"#).map_err(io_err)?;
    writeln!(writer, "  <Document>").map_err(io_err)?;
    writeln!(writer, "    <name>{}</name>", xml_escape(doc_name)).map_err(io_err)?;

    let mut count = 0usize;
    for photo in photos {
        let Some(geo) = &photo.geo else {
            continue;
        };
        writeln!(writer, "    <Placemark>").map_err(io_err)?;
        writeln!(
            writer,
            "      <name>{}</name>",
            xml_escape(photo.editorial.title.as_deref().unwrap_or(&photo.file_name))
        )
        .map_err(io_err)?;
        if let Some(desc) = build_photo_description(photo) {
            writeln!(writer, "      <description>{}</description>", xml_escape(&desc))
                .map_err(io_err)?;
        }
        if let Some(ts) = photo_iso_timestamp(photo) {
            writeln!(
                writer,
                "      <TimeStamp><when>{}</when></TimeStamp>",
                xml_escape(&ts)
            )
            .map_err(io_err)?;
        }
        if let Some(heading) = geo.heading_deg {
            writeln!(writer, "      <LookAt>").map_err(io_err)?;
            writeln!(writer, "        <longitude>{:.6}</longitude>", geo.lon).map_err(io_err)?;
            writeln!(writer, "        <latitude>{:.6}</latitude>", geo.lat).map_err(io_err)?;
            writeln!(writer, "        <heading>{heading:.2}</heading>").map_err(io_err)?;
            writeln!(writer, "        <range>500</range>").map_err(io_err)?;
            writeln!(writer, "      </LookAt>").map_err(io_err)?;
        }
        writeln!(writer, "      <Point>").map_err(io_err)?;
        match geo.altitude_m {
            Some(alt) => {
                writeln!(writer, "        <altitudeMode>absolute</altitudeMode>").map_err(io_err)?;
                writeln!(
                    writer,
                    "        <coordinates>{:.6},{:.6},{alt:.2}</coordinates>",
                    geo.lon, geo.lat
                )
                .map_err(io_err)?;
            }
            None => {
                writeln!(
                    writer,
                    "        <coordinates>{:.6},{:.6}</coordinates>",
                    geo.lon, geo.lat
                )
                .map_err(io_err)?;
            }
        }
        writeln!(writer, "      </Point>").map_err(io_err)?;
        writeln!(writer, "    </Placemark>").map_err(io_err)?;
        count += 1;
    }

    writeln!(writer, "  </Document>").map_err(io_err)?;
    writeln!(writer, "</kml>").map_err(io_err)?;
    Ok(count)
}

/// Convenience helper returning KML 2.2 export as a UTF-8 `String`.
pub fn export_photos_kml_string(photos: &[PhotoRecord], doc_name: &str) -> GrsResult<String> {
    let mut buf = Vec::with_capacity(photos.len() * 320 + 256);
    export_photos_kml(photos, &mut buf, doc_name)?;
    String::from_utf8(buf).map_err(|e| GrsError::Other(format!("UTF-8 encode error: {e}")))
}

/// Exports a [`Track`] as a valid KML 2.2 `<Document>` with `<LineString>` per segment.
/// Returns total points exported.
pub fn export_track_kml<W: Write>(track: &Track, mut writer: W) -> GrsResult<usize> {
    let io_err = |source: std::io::Error| GrsError::Io {
        path: "kml_track_export".to_string(),
        source,
    };

    writeln!(writer, r#"<?xml version="1.0" encoding="UTF-8"?>"#).map_err(io_err)?;
    writeln!(writer, r#"<kml xmlns="http://www.opengis.net/kml/2.2">"#).map_err(io_err)?;
    writeln!(writer, "  <Document>").map_err(io_err)?;
    writeln!(writer, "    <name>{}</name>", xml_escape(&track.name)).map_err(io_err)?;

    let mut total = 0usize;
    for (idx, seg) in track.segments.iter().enumerate() {
        if seg.points.is_empty() {
            continue;
        }
        writeln!(writer, "    <Placemark>").map_err(io_err)?;
        writeln!(
            writer,
            "      <name>{} #{}</name>",
            xml_escape(&track.name),
            idx + 1
        )
        .map_err(io_err)?;
        writeln!(writer, "      <LineString>").map_err(io_err)?;
        writeln!(writer, "        <tessellate>1</tessellate>").map_err(io_err)?;
        write!(writer, "        <coordinates>").map_err(io_err)?;
        for (pi, pt) in seg.points.iter().enumerate() {
            if pi > 0 {
                write!(writer, " ").map_err(io_err)?;
            }
            match pt.ele {
                Some(ele) => write!(writer, "{:.6},{:.6},{ele:.2}", pt.lon, pt.lat).map_err(io_err)?,
                None => write!(writer, "{:.6},{:.6}", pt.lon, pt.lat).map_err(io_err)?,
            }
            total += 1;
        }
        writeln!(writer, "</coordinates>").map_err(io_err)?;
        writeln!(writer, "      </LineString>").map_err(io_err)?;
        writeln!(writer, "    </Placemark>").map_err(io_err)?;
    }

    writeln!(writer, "  </Document>").map_err(io_err)?;
    writeln!(writer, "</kml>").map_err(io_err)?;
    Ok(total)
}

/// Exports photos to GeoSetter-compatible RFC 4180 CSV with `-coordFormat %.6f`.
///
/// Includes both geotagged and untagged photos (leaving GPS columns blank for untagged rows).
/// Returns total rows written (excluding header).
pub fn export_photos_csv<W: Write>(photos: &[PhotoRecord], mut writer: W) -> GrsResult<usize> {
    let io_err = |source: std::io::Error| GrsError::Io {
        path: "csv_export".to_string(),
        source,
    };

    write!(writer, "{CSV_HEADER}\r\n").map_err(io_err)?;

    for photo in photos {
        let source_file = photo.path.to_string_lossy();
        let taken = photo.taken_at.as_deref().unwrap_or("");
        let (lat_s, lon_s, alt_s, head_s) = match &photo.geo {
            Some(g) => (
                format!("{:.6}", g.lat),
                format!("{:.6}", g.lon),
                g.altitude_m.map(|a| format!("{a:.2}")).unwrap_or_default(),
                g.heading_deg.map(|h| format!("{h:.2}")).unwrap_or_default(),
            ),
            None => (String::new(), String::new(), String::new(), String::new()),
        };

        let keywords = photo.editorial.keywords.join("; ");
        let rating = photo
            .editorial
            .rating
            .map(|r| r.to_string())
            .unwrap_or_default();

        let fields: [&str; 16] = [
            source_file.as_ref(),
            &photo.file_name,
            taken,
            &lat_s,
            &lon_s,
            &alt_s,
            &head_s,
            photo.location.sublocation.as_deref().unwrap_or(""),
            photo.location.city.as_deref().unwrap_or(""),
            photo.location.state.as_deref().unwrap_or(""),
            photo.location.country.as_deref().unwrap_or(""),
            photo.location.country_code.as_deref().unwrap_or(""),
            photo.editorial.title.as_deref().unwrap_or(""),
            photo.editorial.caption.as_deref().unwrap_or(""),
            &keywords,
            &rating,
        ];

        for (i, field) in fields.iter().enumerate() {
            if i > 0 {
                write!(writer, ",").map_err(io_err)?;
            }
            write_csv_field(&mut writer, field).map_err(io_err)?;
        }
        write!(writer, "\r\n").map_err(io_err)?;
    }

    Ok(photos.len())
}

/// Convenience helper returning RFC 4180 CSV export as a UTF-8 `String`.
pub fn export_photos_csv_string(photos: &[PhotoRecord]) -> GrsResult<String> {
    let mut buf = Vec::with_capacity(photos.len() * 192 + CSV_HEADER.len() + 4);
    export_photos_csv(photos, &mut buf)?;
    String::from_utf8(buf).map_err(|e| GrsError::Other(format!("UTF-8 encode error: {e}")))
}

fn write_csv_field<W: Write>(writer: &mut W, field: &str) -> std::io::Result<()> {
    let needs_quotes = field
        .bytes()
        .any(|b| matches!(b, b',' | b'"' | b'\r' | b'\n'));
    if !needs_quotes {
        writer.write_all(field.as_bytes())
    } else {
        writer.write_all(b"\"")?;
        for ch in field.chars() {
            if ch == '"' {
                writer.write_all(b"\"\"")?;
            } else {
                write!(writer, "{ch}")?;
            }
        }
        writer.write_all(b"\"")
    }
}

fn xml_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

fn photo_iso_timestamp(photo: &PhotoRecord) -> Option<String> {
    if let Some(ref geo) = photo.geo {
        if let Some(ref ts) = geo.gps_timestamp_utc {
            if !ts.trim().is_empty() {
                return Some(ts.clone());
            }
        }
    }
    if let Some(ms) = photo.taken_at_unix_ms {
        if let Some(dt) = Utc.timestamp_millis_opt(ms).single() {
            return Some(dt.format("%Y-%m-%dT%H:%M:%SZ").to_string());
        }
    }
    photo.taken_at.clone()
}

fn build_photo_description(photo: &PhotoRecord) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    if let Some(cap) = photo
        .editorial
        .caption
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        parts.push(cap.to_string());
    }
    let loc_parts: Vec<&str> = [
        photo.location.sublocation.as_deref(),
        photo.location.city.as_deref(),
        photo.location.state.as_deref(),
        photo.location.country.as_deref(),
    ]
    .into_iter()
    .flatten()
    .map(str::trim)
    .filter(|s| !s.is_empty())
    .collect();
    if !loc_parts.is_empty() {
        parts.push(loc_parts.join(", "));
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(" | "))
    }
}
