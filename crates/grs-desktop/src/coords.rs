/// Smart coordinate parser accepting:
/// - Decimal pairs: `45.9237, 6.8694`, `-33.8688 151.2093`, `45.9237; 6.8694`
/// - Google Maps / OSM URLs: `https://www.google.com/maps/@45.9237,6.8694,15z`, `?q=45.9237,6.8694`, `#map=14/45.9237/6.8694`
/// - DMS strings: `45°55'25.3"N 6°52'09.8"E`, `33d 52m 7.7s S, 151d 12m 33.5s E`
pub fn parse_smart_coordinates(input: &str) -> Option<(f64, f64)> {
    let s = input.trim();
    if s.is_empty() {
        return None;
    }

    // 1. Google Maps @lat,lon or ?q=lat,lon or !3dLAT!4dLON
    if let Some(idx) = s.find("@") {
        let rest = &s[idx + 1..];
        let parts: Vec<&str> = rest.split(',').collect();
        if parts.len() >= 2 {
            if let (Ok(lat), Ok(lon)) = (
                parts[0].trim().parse::<f64>(),
                parts[1].trim().parse::<f64>(),
            ) {
                if valid_lat_lon(lat, lon) {
                    return Some((lat, lon));
                }
            }
        }
    }
    if let Some(idx) = s.find("#map=") {
        let rest = &s[idx + 5..];
        let parts: Vec<&str> = rest.split('/').collect();
        if parts.len() >= 3 {
            if let (Ok(lat), Ok(lon)) = (
                parts[1].trim().parse::<f64>(),
                parts[2].trim().parse::<f64>(),
            ) {
                if valid_lat_lon(lat, lon) {
                    return Some((lat, lon));
                }
            }
        }
    }
    for marker in ["?q=", "&q=", "ll="] {
        if let Some(idx) = s.find(marker) {
            let rest = &s[idx + marker.len()..];
            let chunk = rest.split('&').next().unwrap_or(rest);
            let parts: Vec<&str> = chunk.split(',').collect();
            if parts.len() >= 2 {
                if let (Ok(lat), Ok(lon)) = (
                    parts[0].trim().parse::<f64>(),
                    parts[1].trim().parse::<f64>(),
                ) {
                    if valid_lat_lon(lat, lon) {
                        return Some((lat, lon));
                    }
                }
            }
        }
    }

    // 2. DMS format (contains ° or hemisphere letters N/S + E/W)
    if s.contains('°')
        || ((s.contains('N') || s.contains('S') || s.contains('n') || s.contains('s'))
            && (s.contains('E') || s.contains('W') || s.contains('e') || s.contains('w')))
    {
        if let Some(pair) = parse_dms_pair(s) {
            return Some(pair);
        }
    }

    // 3. Plain decimal pair separated by comma, semicolon, or whitespace
    let cleaned = s.replace([',', ';', '/', '(', ')'], " ");
    let nums: Vec<f64> = cleaned
        .split_whitespace()
        .filter_map(|tok| tok.parse::<f64>().ok())
        .collect();
    if nums.len() >= 2 && valid_lat_lon(nums[0], nums[1]) {
        return Some((nums[0], nums[1]));
    }

    None
}

fn parse_dms_pair(s: &str) -> Option<(f64, f64)> {
    let mut lat: Option<f64> = None;
    let mut lon: Option<f64> = None;
    let mut cur_nums: Vec<f64> = Vec::new();
    let mut num_buf = String::new();

    let flush_num = |buf: &mut String, out: &mut Vec<f64>| {
        if !buf.is_empty() {
            if let Ok(v) = buf.parse::<f64>() {
                out.push(v);
            }
            buf.clear();
        }
    };

    for ch in s.chars() {
        if ch.is_ascii_digit() || ch == '.' || (ch == '-' && num_buf.is_empty()) {
            num_buf.push(ch);
        } else {
            flush_num(&mut num_buf, &mut cur_nums);
            match ch.to_ascii_uppercase() {
                'N' | 'S' => {
                    if let Some(val) = dms_to_dec(&cur_nums) {
                        lat = Some(if ch.eq_ignore_ascii_case(&'S') {
                            -val.abs()
                        } else {
                            val.abs()
                        });
                        cur_nums.clear();
                    }
                }
                'E' | 'W' => {
                    if let Some(val) = dms_to_dec(&cur_nums) {
                        lon = Some(if ch.eq_ignore_ascii_case(&'W') {
                            -val.abs()
                        } else {
                            val.abs()
                        });
                        cur_nums.clear();
                    }
                }
                _ => {}
            }
        }
    }
    if let (Some(la), Some(lo)) = (lat, lon) {
        if valid_lat_lon(la, lo) {
            return Some((la, lo));
        }
    }
    None
}

fn dms_to_dec(nums: &[f64]) -> Option<f64> {
    match nums {
        [d] => Some(*d),
        [d, m] => Some(d.abs() + m.abs() / 60.0),
        [d, m, sec, ..] => Some(d.abs() + m.abs() / 60.0 + sec.abs() / 3600.0),
        _ => None,
    }
}

pub fn valid_lat_lon(lat: f64, lon: f64) -> bool {
    lat.is_finite()
        && lon.is_finite()
        && (-90.0..=90.0).contains(&lat)
        && (-180.0..=180.0).contains(&lon)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_decimal_urls_and_dms() {
        let (la, lo) = parse_smart_coordinates("45.9237, 6.8694").unwrap();
        assert!((la - 45.9237).abs() < 1e-6 && (lo - 6.8694).abs() < 1e-6);

        let (la, lo) =
            parse_smart_coordinates("https://www.google.com/maps/@-33.8688,151.2093,15z").unwrap();
        assert!((la + 33.8688).abs() < 1e-6 && (lo - 151.2093).abs() < 1e-6);

        let (la, lo) =
            parse_smart_coordinates("https://www.openstreetmap.org/#map=14/55.7558/37.6173")
                .unwrap();
        assert!((la - 55.7558).abs() < 1e-6 && (lo - 37.6173).abs() < 1e-6);

        let (la, lo) = parse_smart_coordinates("45°55'25.3\"N 6°52'09.8\"E").unwrap();
        assert!((la - 45.923694).abs() < 1e-4 && (lo - 6.869389).abs() < 1e-4);

        assert!(parse_smart_coordinates("not coords").is_none());
    }
}
