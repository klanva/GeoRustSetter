use serde::{Deserialize, Serialize};

use crate::error::{GrsError, GrsResult};
use crate::model::{EditorialInfo, LocationInfo, PhotoRecord};

/// Photoshop APP13 segment header (`Photoshop 3.0\0`).
pub const PHOTOSHOP_APP13_PREFIX: &[u8] = b"Photoshop 3.0\0";

/// 8BIM Image Resource Block signature.
const BIM_SIGNATURE: &[u8] = b"8BIM";
/// Resource ID for IPTC-NAA record.
const RESOURCE_IPTC_NAA: u16 = 0x0404;
/// Resource ID for IPTC MD5 digest (removed when rewriting IPTC so digest never mismatches).
const RESOURCE_IPTC_DIGEST: u16 = 0x0425;

/// ISO 2022 escape sequence designating UTF-8 in IPTC `1:90 CodedCharacterSet`.
const UTF8_CODED_CHARSET: &[u8] = b"\x1b%G";

/// Structured IPTC-IIM metadata subset supported by GeoRustSetter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct IptcData {
    pub title: Option<String>,
    pub caption: Option<String>,
    pub keywords: Vec<String>,
    pub sublocation: Option<String>,
    pub city: Option<String>,
    pub state: Option<String>,
    pub country_code: Option<String>,
    pub country: Option<String>,
    pub is_utf8: bool,
}

impl IptcData {
    pub fn is_empty(&self) -> bool {
        self.title.is_none()
            && self.caption.is_none()
            && self.keywords.is_empty()
            && self.sublocation.is_none()
            && self.city.is_none()
            && self.state.is_none()
            && self.country_code.is_none()
            && self.country.is_none()
    }

    /// Construct `IptcData` from location & editorial blocks (e.g. from `XmpData` or `PhotoRecord`).
    pub fn from_location_and_editorial(
        location: &LocationInfo,
        editorial: &EditorialInfo,
        utf8: bool,
    ) -> Self {
        Self {
            title: editorial.title.clone(),
            caption: editorial.caption.clone(),
            keywords: editorial.keywords.clone(),
            sublocation: location.sublocation.clone(),
            city: location.city.clone(),
            state: location.state.clone(),
            country_code: location
                .country_code
                .as_deref()
                .map(normalize_iptc_country_code),
            country: location.country.clone(),
            is_utf8: utf8,
        }
    }

    /// Apply IPTC fields onto a `PhotoRecord` (non-empty IPTC values populate empty/EXIF slots).
    pub fn apply_to_photo_record(&self, record: &mut PhotoRecord) {
        if self.sublocation.is_some() {
            record.location.sublocation = self.sublocation.clone();
        }
        if self.city.is_some() {
            record.location.city = self.city.clone();
        }
        if self.state.is_some() {
            record.location.state = self.state.clone();
        }
        if self.country.is_some() {
            record.location.country = self.country.clone();
        }
        if self.country_code.is_some() {
            record.location.country_code = self.country_code.clone();
        }
        if self.title.is_some() {
            record.editorial.title = self.title.clone();
        }
        if self.caption.is_some() {
            record.editorial.caption = self.caption.clone();
        }
        if !self.keywords.is_empty() {
            record.editorial.keywords = self.keywords.clone();
        }
    }
}

/// Parse a JPEG APP13 segment payload (starting with `"Photoshop 3.0\0"`).
pub fn parse_app13(payload: &[u8]) -> GrsResult<IptcData> {
    let Some(mut cursor) = payload.strip_prefix(PHOTOSHOP_APP13_PREFIX) else {
        return Err(GrsError::MalformedMetadata {
            path: "<app13>".into(),
            reason: "APP13 segment does not start with 'Photoshop 3.0\\0'".into(),
        });
    };

    while cursor.len() >= 12 {
        if &cursor[0..4] != BIM_SIGNATURE {
            break;
        }
        let resource_id = u16::from_be_bytes([cursor[4], cursor[5]]);
        let name_len = cursor[6] as usize;
        // Pascal string: 1 length byte + name_len bytes, padded to even total length
        let padded_name_len = if (name_len + 1) % 2 == 0 {
            name_len + 1
        } else {
            name_len + 2
        };
        let size_off = 6 + padded_name_len;
        if cursor.len() < size_off + 4 {
            break;
        }
        let data_len = u32::from_be_bytes([
            cursor[size_off],
            cursor[size_off + 1],
            cursor[size_off + 2],
            cursor[size_off + 3],
        ]) as usize;
        let data_start = size_off + 4;
        if cursor.len() < data_start + data_len {
            break;
        }
        let data_slice = &cursor[data_start..data_start + data_len];
        if resource_id == RESOURCE_IPTC_NAA {
            return parse_iptc_iim(data_slice);
        }
        let padded_data_len = data_len + (data_len % 2);
        let next_off = data_start + padded_data_len;
        if next_off > cursor.len() {
            break;
        }
        cursor = &cursor[next_off..];
    }

    Ok(IptcData::default())
}

/// Parse a raw IPTC-IIM dataset stream (contents of 8BIM resource `0x0404`).
pub fn parse_iptc_iim(bytes: &[u8]) -> GrsResult<IptcData> {
    let mut data = IptcData::default();
    let mut pos = 0usize;

    // First pass check for CodedCharacterSet (1:90)
    let mut raw_entries: Vec<(u8, u8, &[u8])> = Vec::new();
    while pos + 5 <= bytes.len() {
        if bytes[pos] != 0x1C {
            // Skip stray padding bytes
            pos += 1;
            continue;
        }
        let record = bytes[pos + 1];
        let dataset = bytes[pos + 2];
        let raw_len = u16::from_be_bytes([bytes[pos + 3], bytes[pos + 4]]);
        pos += 5;

        let len = if raw_len & 0x8000 == 0 {
            raw_len as usize
        } else {
            let ext_len_bytes = (raw_len & 0x7FFF) as usize;
            if ext_len_bytes == 0 || ext_len_bytes > 4 || pos + ext_len_bytes > bytes.len() {
                break;
            }
            let mut v = 0usize;
            for &b in &bytes[pos..pos + ext_len_bytes] {
                v = (v << 8) | (b as usize);
            }
            pos += ext_len_bytes;
            v
        };

        if pos + len > bytes.len() {
            break;
        }
        let val = &bytes[pos..pos + len];
        pos += len;

        if record == 1 && dataset == 90 && (val == UTF8_CODED_CHARSET || val == b"\x1b%G\0") {
            data.is_utf8 = true;
        }
        raw_entries.push((record, dataset, val));
    }

    for (record, dataset, val) in raw_entries {
        if record != 2 {
            continue;
        }
        let text = decode_iptc_text(val, data.is_utf8);
        let trimmed = text.trim();
        if trimmed.is_empty() {
            continue;
        }
        match dataset {
            5 => data.title = Some(trimmed.to_string()),
            25 => {
                if !data.keywords.iter().any(|k| k == trimmed) {
                    data.keywords.push(trimmed.to_string());
                }
            }
            90 => data.city = Some(trimmed.to_string()),
            92 => data.sublocation = Some(trimmed.to_string()),
            95 => data.state = Some(trimmed.to_string()),
            100 => data.country_code = Some(trimmed.to_string()),
            101 => data.country = Some(trimmed.to_string()),
            120 => data.caption = Some(trimmed.to_string()),
            _ => {}
        }
    }

    Ok(data)
}

fn decode_iptc_text(bytes: &[u8], expect_utf8: bool) -> String {
    let trimmed = bytes.strip_suffix(&[0]).unwrap_or(bytes);
    if let Ok(s) = std::str::from_utf8(trimmed) {
        return s.to_string();
    }
    if expect_utf8 {
        return String::from_utf8_lossy(trimmed).into_owned();
    }
    // ISO-8859-1 fallback
    trimmed.iter().map(|&b| char::from(b)).collect()
}

/// Serialize `IptcData` into raw IPTC-IIM bytes (ready for 8BIM resource `0x0404`).
pub fn serialize_iptc_iim(data: &IptcData, utf8: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(256);

    if utf8 {
        write_dataset(&mut out, 1, 90, UTF8_CODED_CHARSET);
    }
    // ApplicationRecordVersion (2:00) = 4
    write_dataset(&mut out, 2, 0, &[0x00, 0x04]);

    if let Some(title) = &data.title {
        write_text_dataset(&mut out, 2, 5, title, utf8);
    }
    for kw in &data.keywords {
        write_text_dataset(&mut out, 2, 25, kw, utf8);
    }
    if let Some(city) = &data.city {
        write_text_dataset(&mut out, 2, 90, city, utf8);
    }
    if let Some(subloc) = &data.sublocation {
        write_text_dataset(&mut out, 2, 92, subloc, utf8);
    }
    if let Some(state) = &data.state {
        write_text_dataset(&mut out, 2, 95, state, utf8);
    }
    if let Some(cc) = &data.country_code {
        write_text_dataset(&mut out, 2, 100, cc, utf8);
    }
    if let Some(country) = &data.country {
        write_text_dataset(&mut out, 2, 101, country, utf8);
    }
    if let Some(caption) = &data.caption {
        write_text_dataset(&mut out, 2, 120, caption, utf8);
    }

    out
}

fn write_text_dataset(out: &mut Vec<u8>, record: u8, dataset: u8, text: &str, utf8: bool) {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return;
    }
    if utf8 {
        write_dataset(out, record, dataset, trimmed.as_bytes());
    } else {
        let latin1: Vec<u8> = trimmed
            .chars()
            .map(|c| if (c as u32) <= 0xFF { c as u8 } else { b'?' })
            .collect();
        write_dataset(out, record, dataset, &latin1);
    }
}

fn write_dataset(out: &mut Vec<u8>, record: u8, dataset: u8, payload: &[u8]) {
    out.push(0x1C);
    out.push(record);
    out.push(dataset);
    if payload.len() <= 0x7FFF {
        out.extend_from_slice(&(payload.len() as u16).to_be_bytes());
    } else {
        // Extended dataset length (4-byte length count)
        out.extend_from_slice(&(0x8004u16).to_be_bytes());
        out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    }
    out.extend_from_slice(payload);
}

/// Build a full JPEG APP13 segment payload (`Photoshop 3.0\0` + 8BIM blocks),
/// preserving any non-IPTC 8BIM blocks from `existing_app13`.
pub fn build_app13_payload(
    data: &IptcData,
    existing_app13: Option<&[u8]>,
    utf8: bool,
) -> Vec<u8> {
    let mut out = Vec::with_capacity(512);
    out.extend_from_slice(PHOTOSHOP_APP13_PREFIX);

    // Preserve any existing non-0x0404 / non-0x0425 8BIM resources
    if let Some(existing) = existing_app13 {
        if let Some(mut cursor) = existing.strip_prefix(PHOTOSHOP_APP13_PREFIX) {
            while cursor.len() >= 12 {
                if &cursor[0..4] != BIM_SIGNATURE {
                    break;
                }
                let resource_id = u16::from_be_bytes([cursor[4], cursor[5]]);
                let name_len = cursor[6] as usize;
                let padded_name_len = if (name_len + 1) % 2 == 0 {
                    name_len + 1
                } else {
                    name_len + 2
                };
                let size_off = 6 + padded_name_len;
                if cursor.len() < size_off + 4 {
                    break;
                }
                let data_len = u32::from_be_bytes([
                    cursor[size_off],
                    cursor[size_off + 1],
                    cursor[size_off + 2],
                    cursor[size_off + 3],
                ]) as usize;
                let data_start = size_off + 4;
                let padded_data_len = data_len + (data_len % 2);
                let block_end = data_start + padded_data_len;
                if block_end > cursor.len() {
                    break;
                }
                if resource_id != RESOURCE_IPTC_NAA && resource_id != RESOURCE_IPTC_DIGEST {
                    out.extend_from_slice(&cursor[..block_end]);
                }
                cursor = &cursor[block_end..];
            }
        }
    }

    if !data.is_empty() {
        let iptc_bytes = serialize_iptc_iim(data, utf8);
        out.extend_from_slice(BIM_SIGNATURE);
        out.extend_from_slice(&RESOURCE_IPTC_NAA.to_be_bytes());
        // Empty Pascal string (padded to even length = 2 zero bytes)
        out.extend_from_slice(&[0x00, 0x00]);
        out.extend_from_slice(&(iptc_bytes.len() as u32).to_be_bytes());
        out.extend_from_slice(&iptc_bytes);
        if iptc_bytes.len() % 2 == 1 {
            out.push(0x00);
        }
    }

    out
}

/// IPTC-IIM `2:100 Country-PrimaryLocationCode` requires ISO 3166-1 alpha-3 (3 bytes).
/// Convert standard 2-letter ISO 3166-1 alpha-2 codes to alpha-3 so legacy IPTC readers
/// and `ExifTool -validate` accept the tag with zero warnings.
fn normalize_iptc_country_code(code: &str) -> String {
    let upper = code.trim().to_ascii_uppercase();
    if upper.len() == 2 {
        if let Some(a3) = iso_alpha2_to_alpha3(&upper) {
            return a3.to_string();
        }
    }
    upper
}

fn iso_alpha2_to_alpha3(a2: &str) -> Option<&'static str> {
    match a2 {
        "AD" => Some("AND"), "AE" => Some("ARE"), "AF" => Some("AFG"), "AG" => Some("ATG"),
        "AI" => Some("AIA"), "AL" => Some("ALB"), "AM" => Some("ARM"), "AO" => Some("AGO"),
        "AQ" => Some("ATA"), "AR" => Some("ARG"), "AS" => Some("ASM"), "AT" => Some("AUT"),
        "AU" => Some("AUS"), "AW" => Some("ABW"), "AX" => Some("ALA"), "AZ" => Some("AZE"),
        "BA" => Some("BIH"), "BB" => Some("BRB"), "BD" => Some("BGD"), "BE" => Some("BEL"),
        "BF" => Some("BFA"), "BG" => Some("BGR"), "BH" => Some("BHR"), "BI" => Some("BDI"),
        "BJ" => Some("BEN"), "BL" => Some("BLM"), "BM" => Some("BMU"), "BN" => Some("BRN"),
        "BO" => Some("BOL"), "BQ" => Some("BES"), "BR" => Some("BRA"), "BS" => Some("BHS"),
        "BT" => Some("BTN"), "BV" => Some("BVT"), "BW" => Some("BWA"), "BY" => Some("BLR"),
        "BZ" => Some("BLZ"), "CA" => Some("CAN"), "CC" => Some("CCK"), "CD" => Some("COD"),
        "CF" => Some("CAF"), "CG" => Some("COG"), "CH" => Some("CHE"), "CI" => Some("CIV"),
        "CK" => Some("COK"), "CL" => Some("CHL"), "CM" => Some("CMR"), "CN" => Some("CHN"),
        "CO" => Some("COL"), "CR" => Some("CRI"), "CU" => Some("CUB"), "CV" => Some("CPV"),
        "CW" => Some("CUW"), "CX" => Some("CXR"), "CY" => Some("CYP"), "CZ" => Some("CZE"),
        "DE" => Some("DEU"), "DJ" => Some("DJI"), "DK" => Some("DNK"), "DM" => Some("DMA"),
        "DO" => Some("DOM"), "DZ" => Some("DZA"), "EC" => Some("ECU"), "EE" => Some("EST"),
        "EG" => Some("EGY"), "EH" => Some("ESH"), "ER" => Some("ERI"), "ES" => Some("ESP"),
        "ET" => Some("ETH"), "FI" => Some("FIN"), "FJ" => Some("FJI"), "FK" => Some("FLK"),
        "FM" => Some("FSM"), "FO" => Some("FRO"), "FR" => Some("FRA"), "GA" => Some("GAB"),
        "GB" => Some("GBR"), "GD" => Some("GRD"), "GE" => Some("GEO"), "GF" => Some("GUF"),
        "GG" => Some("GGY"), "GH" => Some("GHA"), "GI" => Some("GIB"), "GL" => Some("GRL"),
        "GM" => Some("GMB"), "GN" => Some("GIN"), "GP" => Some("GLP"), "GQ" => Some("GNQ"),
        "GR" => Some("GRC"), "GS" => Some("SGS"), "GT" => Some("GTM"), "GU" => Some("GUM"),
        "GW" => Some("GNB"), "GY" => Some("GUY"), "HK" => Some("HKG"), "HM" => Some("HMD"),
        "HN" => Some("HND"), "HR" => Some("HRV"), "HT" => Some("HTI"), "HU" => Some("HUN"),
        "ID" => Some("IDN"), "IE" => Some("IRL"), "IL" => Some("ISR"), "IM" => Some("IMN"),
        "IN" => Some("IND"), "IO" => Some("IOT"), "IQ" => Some("IRQ"), "IR" => Some("IRN"),
        "IS" => Some("ISL"), "IT" => Some("ITA"), "JE" => Some("JEY"), "JM" => Some("JAM"),
        "JO" => Some("JOR"), "JP" => Some("JPN"), "KE" => Some("KEN"), "KG" => Some("KGZ"),
        "KH" => Some("KHM"), "KI" => Some("KIR"), "KM" => Some("COM"), "KN" => Some("KNA"),
        "KP" => Some("PRK"), "KR" => Some("KOR"), "KW" => Some("KWT"), "KY" => Some("CYM"),
        "KZ" => Some("KAZ"), "LA" => Some("LAO"), "LB" => Some("LBN"), "LC" => Some("LCA"),
        "LI" => Some("LIE"), "LK" => Some("LKA"), "LR" => Some("LBR"), "LS" => Some("LSO"),
        "LT" => Some("LTU"), "LU" => Some("LUX"), "LV" => Some("LVA"), "LY" => Some("LBY"),
        "MA" => Some("MAR"), "MC" => Some("MCO"), "MD" => Some("MDA"), "ME" => Some("MNE"),
        "MF" => Some("MAF"), "MG" => Some("MDG"), "MH" => Some("MHL"), "MK" => Some("MKD"),
        "ML" => Some("MLI"), "MM" => Some("MMR"), "MN" => Some("MNG"), "MO" => Some("MAC"),
        "MP" => Some("MNP"), "MQ" => Some("MTQ"), "MR" => Some("MRT"), "MS" => Some("MSR"),
        "MT" => Some("MLT"), "MU" => Some("MUS"), "MV" => Some("MDV"), "MW" => Some("MWI"),
        "MX" => Some("MEX"), "MY" => Some("MYS"), "MZ" => Some("MOZ"), "NA" => Some("NAM"),
        "NC" => Some("NCL"), "NE" => Some("NER"), "NF" => Some("NFK"), "NG" => Some("NGA"),
        "NI" => Some("NIC"), "NL" => Some("NLD"), "NO" => Some("NOR"), "NP" => Some("NPL"),
        "NR" => Some("NRU"), "NU" => Some("NIU"), "NZ" => Some("NZL"), "OM" => Some("OMN"),
        "PA" => Some("PAN"), "PE" => Some("PER"), "PF" => Some("PYF"), "PG" => Some("PNG"),
        "PH" => Some("PHL"), "PK" => Some("PAK"), "PL" => Some("POL"), "PM" => Some("SPM"),
        "PN" => Some("PCN"), "PR" => Some("PRI"), "PS" => Some("PSE"), "PT" => Some("PRT"),
        "PW" => Some("PLW"), "PY" => Some("PRY"), "QA" => Some("QAT"), "RE" => Some("REU"),
        "RO" => Some("ROU"), "RS" => Some("SRB"), "RU" => Some("RUS"), "RW" => Some("RWA"),
        "SA" => Some("SAU"), "SB" => Some("SLB"), "SC" => Some("SYC"), "SD" => Some("SDN"),
        "SE" => Some("SWE"), "SG" => Some("SGP"), "SH" => Some("SHN"), "SI" => Some("SVN"),
        "SJ" => Some("SJM"), "SK" => Some("SVK"), "SL" => Some("SLE"), "SM" => Some("SMR"),
        "SN" => Some("SEN"), "SO" => Some("SOM"), "SR" => Some("SUR"), "SS" => Some("SSD"),
        "ST" => Some("STP"), "SV" => Some("SLV"), "SX" => Some("SXM"), "SY" => Some("SYR"),
        "SZ" => Some("SWZ"), "TC" => Some("TCA"), "TD" => Some("TCD"), "TF" => Some("ATF"),
        "TG" => Some("TGO"), "TH" => Some("THA"), "TJ" => Some("TJK"), "TK" => Some("TKL"),
        "TL" => Some("TLS"), "TM" => Some("TKM"), "TN" => Some("TUN"), "TO" => Some("TON"),
        "TR" => Some("TUR"), "TT" => Some("TTO"), "TV" => Some("TUV"), "TW" => Some("TWN"),
        "TZ" => Some("TZA"), "UA" => Some("UKR"), "UG" => Some("UGA"), "UM" => Some("UMI"),
        "US" => Some("USA"), "UY" => Some("URY"), "UZ" => Some("UZB"), "VA" => Some("VAT"),
        "VC" => Some("VCT"), "VE" => Some("VEN"), "VG" => Some("VGB"), "VI" => Some("VIR"),
        "VN" => Some("VNM"), "VU" => Some("VUT"), "WF" => Some("WLF"), "WS" => Some("WSM"),
        "YE" => Some("YEM"), "YT" => Some("MYT"), "ZA" => Some("ZAF"), "ZM" => Some("ZMB"),
        "ZW" => Some("ZWE"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iptc_app13_utf8_roundtrip() {
        let orig = IptcData {
            title: Some("Красная площадь".into()),
            caption: Some("Evening view of Moscow centre".into()),
            keywords: vec!["москва".into(), "travel".into(), "architecture".into()],
            sublocation: Some("Red Square".into()),
            city: Some("Москва".into()),
            state: Some("Moscow".into()),
            country_code: Some("RU".into()),
            country: Some("Russia".into()),
            is_utf8: true,
        };

        let app13 = build_app13_payload(&orig, None, true);
        let parsed = parse_app13(&app13).unwrap();
        assert_eq!(parsed, orig);
    }

    #[test]
    fn iptc_preserves_other_8bim_resources() {
        let mut existing = Vec::new();
        existing.extend_from_slice(PHOTOSHOP_APP13_PREFIX);
        // Custom 8BIM block 0x040A (Copyright Flag = 1)
        existing.extend_from_slice(b"8BIM");
        existing.extend_from_slice(&0x040Au16.to_be_bytes());
        existing.extend_from_slice(&[0x00, 0x00]);
        existing.extend_from_slice(&1u32.to_be_bytes());
        existing.extend_from_slice(&[0x01, 0x00]); // padded to even

        let data = IptcData {
            city: Some("Tokyo".into()),
            is_utf8: true,
            ..Default::default()
        };
        let rebuilt = build_app13_payload(&data, Some(&existing), true);
        // Verify 0x040A still exists in rebuilt payload
        assert!(rebuilt.windows(6).any(|w| w == b"8BIM\x04\x0A"));
        let parsed = parse_app13(&rebuilt).unwrap();
        assert_eq!(parsed.city.as_deref(), Some("Tokyo"));
    }
}
