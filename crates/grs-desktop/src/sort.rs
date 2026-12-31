use std::cmp::Ordering;

use grs_core::PhotoRecord;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum SortBy {
    FileName,
    #[default]
    TakenAt,
    FileSize,
    City,
    Rating,
}

impl SortBy {
    /// Default direction when the user switches to this sort key in the UI.
    pub fn default_desc(self) -> bool {
        matches!(self, Self::FileSize | Self::Rating)
    }

    /// Stable persistence key for `settings.json`.
    pub fn as_key(self) -> &'static str {
        match self {
            Self::TakenAt => "taken_at",
            Self::FileName => "file_name",
            Self::FileSize => "file_size",
            Self::City => "city",
            Self::Rating => "rating",
        }
    }

    /// Parses a persistence key from `settings.json`, falling back to `TakenAt`.
    pub fn from_key(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "file_name" | "filename" | "name" => Self::FileName,
            "file_size" | "filesize" | "size" => Self::FileSize,
            "city" => Self::City,
            "rating" => Self::Rating,
            _ => Self::TakenAt,
        }
    }
}

/// Returns the timestamp in Unix milliseconds used strictly for UI sorting:
/// prefers EXIF/metadata `taken_at_unix_ms`, then falls back to `mtime_ns`, then `ctime_ns`.
/// Leaves `PhotoRecord::taken_at_unix_ms` untouched so GPX sync never uses file mtime.
pub fn effective_sort_timestamp_ms(p: &PhotoRecord) -> Option<i64> {
    p.taken_at_unix_ms
        .or_else(|| (p.mtime_ns > 0).then_some(p.mtime_ns / 1_000_000))
        .or_else(|| p.ctime_ns.filter(|&c| c > 0).map(|c| c / 1_000_000))
}

#[derive(Debug, Clone, Copy)]
enum Chunk<'a> {
    Num(&'a str),
    Text(&'a str),
}

struct ChunkIter<'a> {
    rest: &'a str,
}

impl<'a> ChunkIter<'a> {
    fn new(s: &'a str) -> Self {
        Self { rest: s }
    }
}

impl<'a> Iterator for ChunkIter<'a> {
    type Item = Chunk<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        let bytes = self.rest.as_bytes();
        let &first = bytes.first()?;
        if first.is_ascii_digit() {
            let mut end = 1;
            while end < bytes.len() && bytes[end].is_ascii_digit() {
                end += 1;
            }
            let (head, tail) = self.rest.split_at(end);
            self.rest = tail;
            Some(Chunk::Num(head))
        } else {
            let mut end = 0;
            for (idx, ch) in self.rest.char_indices() {
                if ch.is_ascii_digit() {
                    break;
                }
                end = idx + ch.len_utf8();
            }
            let (head, tail) = self.rest.split_at(end);
            self.rest = tail;
            Some(Chunk::Text(head))
        }
    }
}

#[inline]
fn strip_leading_zeros(digits: &str) -> &str {
    let trimmed = digits.trim_start_matches('0');
    if trimmed.is_empty() {
        "0"
    } else {
        trimmed
    }
}

#[inline]
fn folded_char_keys(s: &str) -> impl Iterator<Item = (char, u8)> + '_ {
    s.chars().flat_map(|ch| {
        if ch == 'ё' || ch == 'Ё' {
            vec![('е', 1u8)]
        } else if ch == 'е' || ch == 'Е' {
            vec![('е', 0u8)]
        } else {
            ch.to_lowercase().map(|lc| (lc, 0u8)).collect()
        }
    })
}

fn cmp_num_chunks(a: &str, b: &str) -> Ordering {
    let sa = strip_leading_zeros(a);
    let sb = strip_leading_zeros(b);
    sa.len().cmp(&sb.len()).then_with(|| sa.cmp(sb))
}

fn cmp_text_chunks(a: &str, b: &str) -> Ordering {
    let mut ia = folded_char_keys(a);
    let mut ib = folded_char_keys(b);
    loop {
        match (ia.next(), ib.next()) {
            (Some(ka), Some(kb)) => {
                let ord = ka.cmp(&kb);
                if ord != Ordering::Equal {
                    return ord;
                }
            }
            (Some(_), None) => return Ordering::Greater,
            (None, Some(_)) => return Ordering::Less,
            (None, None) => return Ordering::Equal,
        }
    }
}

fn cmp_num_vs_text(num: &str, text: &str) -> Ordering {
    let d = num.chars().next().unwrap_or('0');
    let t = folded_char_keys(text).next().unwrap_or(('\0', 0));
    (d, 0u8).cmp(&t)
}

/// Natural, case-insensitive, Russian `ё`-aware comparator with overflow-free numeric chunks
/// and a strict total order tie-break (`a.cmp(b)`).
///
/// Guarantees:
/// - `IMG_2.jpg < img_10.jpg < IMG_100.jpg` (arbitrary-length digits, zero integer overflow)
/// - `a.jpg < B.jpg`
/// - `Анапа.jpg < Ель.jpg < Ёжик.jpg < Ялта.jpg` (`ё` sorts directly after `е`, not before `а` or after `я`)
/// - Strict antisymmetry & transitivity across all UTF-8 strings.
pub fn natural_cmp_ci(a: &str, b: &str) -> Ordering {
    let mut ia = ChunkIter::new(a);
    let mut ib = ChunkIter::new(b);
    loop {
        let ord = match (ia.next(), ib.next()) {
            (Some(Chunk::Num(na)), Some(Chunk::Num(nb))) => cmp_num_chunks(na, nb),
            (Some(Chunk::Text(ta)), Some(Chunk::Text(tb))) => cmp_text_chunks(ta, tb),
            (Some(Chunk::Num(na)), Some(Chunk::Text(tb))) => cmp_num_vs_text(na, tb),
            (Some(Chunk::Text(ta)), Some(Chunk::Num(nb))) => cmp_num_vs_text(nb, ta).reverse(),
            (Some(_), None) => return Ordering::Greater,
            (None, Some(_)) => return Ordering::Less,
            (None, None) => break,
        };
        if ord != Ordering::Equal {
            return ord;
        }
    }
    a.cmp(b)
}

#[inline]
fn cmp_opt_nulls_last<T>(
    a: Option<T>,
    b: Option<T>,
    desc: bool,
    cmp_some: impl FnOnce(T, T) -> Ordering,
) -> Ordering {
    match (a, b) {
        (Some(x), Some(y)) => {
            let ord = cmp_some(x, y);
            if desc {
                ord.reverse()
            } else {
                ord
            }
        }
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

#[inline]
fn opt_city(p: &PhotoRecord) -> Option<&str> {
    p.location
        .city
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

#[inline]
fn opt_rating(p: &PhotoRecord) -> Option<i8> {
    p.editorial.rating.filter(|&r| r > 0)
}

/// Deterministic photo comparator enforcing strict `NULLS LAST` in BOTH `Asc` and `Desc`,
/// natural case-insensitive filename/city comparison, timestamp fallback (`taken_at -> mtime -> ctime`),
/// and stable non-inverted secondary tie-breakers.
pub fn compare_photos(a: &PhotoRecord, b: &PhotoRecord, sort_by: SortBy, desc: bool) -> Ordering {
    let tie = || natural_cmp_ci(&a.file_name, &b.file_name).then_with(|| a.path.cmp(&b.path));

    match sort_by {
        SortBy::TakenAt => cmp_opt_nulls_last(
            effective_sort_timestamp_ms(a),
            effective_sort_timestamp_ms(b),
            desc,
            |x, y| x.cmp(&y),
        )
        .then_with(tie),
        SortBy::FileName => {
            let ord = natural_cmp_ci(&a.file_name, &b.file_name);
            (if desc { ord.reverse() } else { ord }).then_with(|| a.path.cmp(&b.path))
        }
        SortBy::FileSize => {
            let ord = a.file_size.cmp(&b.file_size);
            (if desc { ord.reverse() } else { ord }).then_with(tie)
        }
        SortBy::City => cmp_opt_nulls_last(opt_city(a), opt_city(b), desc, natural_cmp_ci)
            .then_with(|| {
                cmp_opt_nulls_last(
                    effective_sort_timestamp_ms(a),
                    effective_sort_timestamp_ms(b),
                    false,
                    |x, y| x.cmp(&y),
                )
            })
            .then_with(tie),
        SortBy::Rating => cmp_opt_nulls_last(opt_rating(a), opt_rating(b), desc, |x, y| x.cmp(&y))
            .then_with(|| {
                cmp_opt_nulls_last(
                    effective_sort_timestamp_ms(a),
                    effective_sort_timestamp_ms(b),
                    false,
                    |x, y| x.cmp(&y),
                )
            })
            .then_with(tie),
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use grs_core::{CameraInfo, EditorialInfo, LocationInfo, PhotoFormat};

    use super::*;

    fn rec(
        name: &str,
        taken_ms: Option<i64>,
        mtime_ns: i64,
        ctime_ns: Option<i64>,
        file_size: u64,
        city: Option<&str>,
        rating: Option<i8>,
    ) -> PhotoRecord {
        PhotoRecord {
            path: PathBuf::from(format!("C:\\photos\\{name}")),
            file_name: name.to_string(),
            file_size,
            mtime_ns,
            ctime_ns,
            metadata_loaded: true,
            format: PhotoFormat::Jpeg,
            has_sidecar_xmp: false,
            sidecar_path: None,
            taken_at: None,
            taken_at_unix_ms: taken_ms,
            tz_offset: None,
            geo: None,
            location: LocationInfo {
                city: city.map(str::to_string),
                ..Default::default()
            },
            camera: CameraInfo::default(),
            editorial: EditorialInfo {
                rating,
                ..Default::default()
            },
            parse_warning: None,
        }
    }

    fn sort_names(items: &[PhotoRecord], sort_by: SortBy, desc: bool) -> Vec<String> {
        let mut v = items.to_vec();
        v.sort_by(|a, b| compare_photos(a, b, sort_by, desc));
        v.into_iter().map(|p| p.file_name).collect()
    }

    #[test]
    fn sort_by_keys_and_defaults() {
        assert!(!SortBy::TakenAt.default_desc());
        assert!(!SortBy::FileName.default_desc());
        assert!(!SortBy::City.default_desc());
        assert!(SortBy::FileSize.default_desc());
        assert!(SortBy::Rating.default_desc());

        for kind in [
            SortBy::TakenAt,
            SortBy::FileName,
            SortBy::FileSize,
            SortBy::City,
            SortBy::Rating,
        ] {
            assert_eq!(SortBy::from_key(kind.as_key()), kind);
        }
        assert_eq!(SortBy::from_key("unknown"), SortBy::TakenAt);
    }

    #[test]
    fn taken_at_asc_and_desc_with_fallbacks_and_nulls_last() {
        let items = vec![
            rec("no_date.jpg", None, 0, None, 10, None, None),
            rec("ctime_only.jpg", None, 0, Some(300_000_000_000), 10, None, None),
            rec("mtime_only.jpg", None, 200_000_000_000, None, 10, None, None),
            rec("exif_early_b.jpg", Some(100_000), 0, None, 10, None, None),
            rec("exif_early_a.jpg", Some(100_000), 0, None, 10, None, None),
            rec("exif_late.jpg", Some(400_000), 0, None, 10, None, None),
        ];

        assert_eq!(
            sort_names(&items, SortBy::TakenAt, false),
            vec![
                "exif_early_a.jpg",
                "exif_early_b.jpg",
                "mtime_only.jpg",
                "ctime_only.jpg",
                "exif_late.jpg",
                "no_date.jpg",
            ]
        );
        assert_eq!(
            sort_names(&items, SortBy::TakenAt, true),
            vec![
                "exif_late.jpg",
                "ctime_only.jpg",
                "mtime_only.jpg",
                "exif_early_a.jpg",
                "exif_early_b.jpg",
                "no_date.jpg",
            ]
        );
    }

    #[test]
    fn filename_natural_ci_and_cyrillic_yo_asc_and_desc() {
        let items = vec![
            rec("IMG_100.jpg", None, 0, None, 0, None, None),
            rec("img_10.jpg", None, 0, None, 0, None, None),
            rec("IMG_2.jpg", None, 0, None, 0, None, None),
            rec("IMG_1.jpg", None, 0, None, 0, None, None),
            rec("B.jpg", None, 0, None, 0, None, None),
            rec("a.jpg", None, 0, None, 0, None, None),
            rec("Ялта.jpg", None, 0, None, 0, None, None),
            rec("Ёжик.jpg", None, 0, None, 0, None, None),
            rec("Ель.jpg", None, 0, None, 0, None, None),
            rec("Анапа.jpg", None, 0, None, 0, None, None),
        ];

        let asc = sort_names(&items, SortBy::FileName, false);
        assert_eq!(
            asc,
            vec![
                "a.jpg",
                "B.jpg",
                "IMG_1.jpg",
                "IMG_2.jpg",
                "img_10.jpg",
                "IMG_100.jpg",
                "Анапа.jpg",
                "Ель.jpg",
                "Ёжик.jpg",
                "Ялта.jpg",
            ]
        );
        let mut expected_desc = asc.clone();
        expected_desc.reverse();
        assert_eq!(sort_names(&items, SortBy::FileName, true), expected_desc);

        // Overflow-free comparison on >u128 numeric IDs
        assert_eq!(
            natural_cmp_ci(
                "999999999999999999999999999999.jpg",
                "1000000000000000000000000000000.jpg"
            ),
            Ordering::Less
        );
    }

    #[test]
    fn file_size_asc_and_desc_with_stable_tie_break() {
        let items = vec![
            rec("big.jpg", None, 0, None, 5_000_000, None, None),
            rec("mid_b.jpg", None, 0, None, 1_024, None, None),
            rec("mid_a.jpg", None, 0, None, 1_024, None, None),
            rec("empty.jpg", None, 0, None, 0, None, None),
        ];

        assert_eq!(
            sort_names(&items, SortBy::FileSize, false),
            vec!["empty.jpg", "mid_a.jpg", "mid_b.jpg", "big.jpg"]
        );
        assert_eq!(
            sort_names(&items, SortBy::FileSize, true),
            vec!["big.jpg", "mid_a.jpg", "mid_b.jpg", "empty.jpg"]
        );
    }

    #[test]
    fn city_asc_and_desc_empty_and_none_always_last() {
        let items = vec![
            rec("none.jpg", Some(10), 0, None, 0, None, None),
            rec("empty.jpg", Some(20), 0, None, 0, Some(""), None),
            rec("spaces.jpg", Some(30), 0, None, 0, Some("   "), None),
            rec("sharm_late.jpg", Some(200), 0, None, 0, Some("Шарм-эль-Шейх"), None),
            rec("sharm_early.jpg", Some(100), 0, None, 0, Some("Шарм-эль-Шейх"), None),
            rec("anapa.jpg", Some(50), 0, None, 0, Some("Анапа"), None),
            rec("yoshkar.jpg", Some(60), 0, None, 0, Some("ёшкар"), None),
            rec("ekat.jpg", Some(70), 0, None, 0, Some("Екатеринбург"), None),
        ];

        assert_eq!(
            sort_names(&items, SortBy::City, false),
            vec![
                "anapa.jpg",
                "ekat.jpg",
                "yoshkar.jpg",
                "sharm_early.jpg",
                "sharm_late.jpg",
                "none.jpg",
                "empty.jpg",
                "spaces.jpg",
            ]
        );
        assert_eq!(
            sort_names(&items, SortBy::City, true),
            vec![
                "sharm_early.jpg",
                "sharm_late.jpg",
                "yoshkar.jpg",
                "ekat.jpg",
                "anapa.jpg",
                "none.jpg",
                "empty.jpg",
                "spaces.jpg",
            ]
        );
    }

    #[test]
    fn rating_asc_and_desc_zero_and_none_always_last() {
        let items = vec![
            rec("unrated_none.jpg", Some(1), 0, None, 0, None, None),
            rec("unrated_zero.jpg", Some(2), 0, None, 0, None, Some(0)),
            rec("r1.jpg", Some(3), 0, None, 0, None, Some(1)),
            rec("r3_late.jpg", Some(50), 0, None, 0, None, Some(3)),
            rec("r3_early.jpg", Some(10), 0, None, 0, None, Some(3)),
            rec("r5.jpg", Some(4), 0, None, 0, None, Some(5)),
        ];

        assert_eq!(
            sort_names(&items, SortBy::Rating, false),
            vec![
                "r1.jpg",
                "r3_early.jpg",
                "r3_late.jpg",
                "r5.jpg",
                "unrated_none.jpg",
                "unrated_zero.jpg",
            ]
        );
        assert_eq!(
            sort_names(&items, SortBy::Rating, true),
            vec![
                "r5.jpg",
                "r3_early.jpg",
                "r3_late.jpg",
                "r1.jpg",
                "unrated_none.jpg",
                "unrated_zero.jpg",
            ]
        );
    }

    #[test]
    fn total_order_antisymmetry_and_transitivity() {
        let pool = vec![
            rec("a.jpg", Some(1), 0, None, 10, Some("Анапа"), Some(5)),
            rec("B.jpg", Some(1), 0, None, 10, Some("Ель"), Some(3)),
            rec("IMG_2.jpg", None, 2_000_000, None, 20, Some("Ёжик"), Some(0)),
            rec("img_10.jpg", None, 0, Some(3_000_000), 20, Some(""), None),
            rec("IMG_02.jpg", None, 0, None, 20, None, Some(3)),
            rec("2.jpg", Some(2), 0, None, 5, Some(" Шарм "), Some(1)),
        ];

        for sort_by in [
            SortBy::TakenAt,
            SortBy::FileName,
            SortBy::FileSize,
            SortBy::City,
            SortBy::Rating,
        ] {
            for desc in [false, true] {
                for a in &pool {
                    assert_eq!(compare_photos(a, a, sort_by, desc), Ordering::Equal);
                    for b in &pool {
                        let ab = compare_photos(a, b, sort_by, desc);
                        let ba = compare_photos(b, a, sort_by, desc);
                        assert_eq!(
                            ab,
                            ba.reverse(),
                            "antisymmetry violated for {sort_by:?} desc={desc}: {} vs {}",
                            a.file_name,
                            b.file_name
                        );
                        for c in &pool {
                            let bc = compare_photos(b, c, sort_by, desc);
                            let ac = compare_photos(a, c, sort_by, desc);
                            if ab == Ordering::Less && bc == Ordering::Less {
                                assert_eq!(ac, Ordering::Less, "transitivity violated");
                            }
                            if ab == Ordering::Equal && bc == Ordering::Equal {
                                assert_eq!(ac, Ordering::Equal, "equivalence violated");
                            }
                        }
                    }
                }
            }
        }
    }
}
