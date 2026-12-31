use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::sync::OnceLock;

use crate::error::{GrsError, GrsResult};

/// Clean-room curated sensor crop-factor database (35mm full-frame equivalent).
///
/// Full-frame (36×24 mm) = `1.0`.
/// APS-C Nikon/Sony/Fuji/Pentax = `1.5`, Canon APS-C = `1.6`, Canon APS-H = `1.3`.
/// Micro Four Thirds = `2.0`, 1-inch = `2.7`, 44×33 mm medium format = `0.79`,
/// 53.4×40 mm medium format = `0.64`.
#[derive(Debug, Clone)]
pub struct CameraDb {
    exact: HashMap<String, f32>,
}

static BUILTIN_DB: OnceLock<CameraDb> = OnceLock::new();

impl Default for CameraDb {
    fn default() -> Self {
        Self::builtin()
    }
}

impl CameraDb {
    /// Construct the built-in curated camera crop-factor database (130+ bodies).
    pub fn builtin() -> Self {
        let mut exact = HashMap::with_capacity(200);
        for &(key, factor) in BUILTIN_CAMERAS {
            exact.insert(normalize_key(key), factor);
        }
        Self { exact }
    }

    /// Load a user custom `cameras.txt` file on top of the built-in database.
    ///
    /// Format: one entry per line `Make Model = CropFactor` (comments start with `#` or `;`).
    pub fn from_file(path: &Path) -> GrsResult<Self> {
        let mut db = Self::builtin();
        db.load_custom_file(path)?;
        Ok(db)
    }

    /// Merge custom `Make Model = CropFactor` entries from a text file.
    pub fn load_custom_file(&mut self, path: &Path) -> GrsResult<usize> {
        let file = File::open(path).map_err(|source| GrsError::Io {
            path: path.display().to_string(),
            source,
        })?;
        let reader = BufReader::new(file);
        let mut loaded = 0usize;
        for line in reader.lines() {
            let line = line.map_err(|source| GrsError::Io {
                path: path.display().to_string(),
                source,
            })?;
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with(';') {
                continue;
            }
            if let Some((name_part, val_part)) = trimmed.split_once('=') {
                let val_str = val_part
                    .split(['#', ';'])
                    .next()
                    .unwrap_or("")
                    .trim()
                    .replace(',', ".");
                if let Ok(factor) = val_str.parse::<f32>() {
                    if factor.is_finite() && factor > 0.05 && factor < 50.0 {
                        let key = normalize_key(name_part);
                        if !key.is_empty() {
                            self.exact.insert(key, factor);
                            loaded += 1;
                        }
                    }
                }
            }
        }
        Ok(loaded)
    }

    /// Insert or override a single camera entry (`"Canon EOS R5"`, `1.0`).
    pub fn insert(&mut self, make_model: &str, crop_factor: f32) {
        let key = normalize_key(make_model);
        if !key.is_empty() && crop_factor.is_finite() && crop_factor > 0.05 {
            self.exact.insert(key, crop_factor);
        }
    }

    /// Number of explicit body entries in the database.
    pub fn len(&self) -> usize {
        self.exact.len()
    }

    /// Whether the database has no entries.
    pub fn is_empty(&self) -> bool {
        self.exact.is_empty()
    }

    /// Look up the sensor crop factor for `(make, model)`.
    ///
    /// Tries:
    /// 1. Exact combined `make + model` (deduplicating repeated make prefix in model).
    /// 2. Exact `model` alone.
    /// 3. Normalized vendor alias + `model`.
    /// 4. Smart prefix / sensor-class fallback.
    pub fn lookup(&self, make: &str, model: &str) -> Option<f32> {
        let combined = build_combined_key(make, model);
        if !combined.is_empty() {
            if let Some(&v) = self.exact.get(&combined) {
                return Some(v);
            }
        }

        let norm_model = normalize_key(model);
        if !norm_model.is_empty() {
            if let Some(&v) = self.exact.get(&norm_model) {
                return Some(v);
            }
        }

        let norm_make = canonical_make(make);
        if !norm_make.is_empty() && !norm_model.is_empty() {
            let aliased = if norm_model.starts_with(norm_make) {
                norm_model.clone()
            } else {
                format!("{norm_make} {norm_model}")
            };
            if let Some(&v) = self.exact.get(&aliased) {
                return Some(v);
            }
        }

        fallback_crop_factor(norm_make, &norm_model, &combined)
    }
}

/// Global lookup using the built-in curated camera crop-factor database.
pub fn lookup_crop_factor(make: &str, model: &str) -> Option<f32> {
    let db = BUILTIN_DB.get_or_init(CameraDb::builtin);
    db.lookup(make, model)
}

fn normalize_key(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut prev_space = true;
    for ch in raw.chars() {
        let c = ch.to_ascii_lowercase();
        if c.is_ascii_alphanumeric() || c == '-' || c == '+' {
            out.push(c);
            prev_space = false;
        } else if !prev_space {
            out.push(' ');
            prev_space = true;
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

fn canonical_make(make: &str) -> &'static str {
    let m = normalize_key(make);
    if m.contains("canon") {
        "canon"
    } else if m.contains("nikon") {
        "nikon"
    } else if m.contains("sony") {
        "sony"
    } else if m.contains("fuji") {
        "fujifilm"
    } else if m.contains("olympus") || m.contains("om digital") || m.contains("om system") {
        "olympus"
    } else if m.contains("panasonic") || m.contains("lumix") {
        "panasonic"
    } else if m.contains("leica") {
        "leica"
    } else if m.contains("pentax") || m.contains("ricoh") {
        "pentax"
    } else if m.contains("hasselblad") {
        "hasselblad"
    } else if m.contains("phase one") || m.contains("phaseone") {
        "phase one"
    } else if m.contains("dji") {
        "dji"
    } else if m.contains("apple") {
        "apple"
    } else if m.contains("samsung") {
        "samsung"
    } else if m.contains("gopro") {
        "gopro"
    } else if m.contains("sigma") {
        "sigma"
    } else {
        ""
    }
}

fn build_combined_key(make: &str, model: &str) -> String {
    let mk = normalize_key(make);
    let md = normalize_key(model);
    if mk.is_empty() {
        return md;
    }
    if md.is_empty() {
        return mk;
    }
    // Avoid duplicating make when EXIF Model already begins with Make (e.g. "Canon" + "Canon EOS R5")
    let first_word_make = mk.split_whitespace().next().unwrap_or("");
    if md == mk || (!first_word_make.is_empty() && md.starts_with(first_word_make)) {
        md
    } else {
        format!("{mk} {md}")
    }
}

fn fallback_crop_factor(make: &str, model: &str, combined: &str) -> Option<f32> {
    if model.is_empty() && make.is_empty() {
        return None;
    }

    // Medium format families
    if make == "phase one" || combined.contains("iq4") || combined.contains("iq3") {
        return Some(0.64);
    }
    if make == "hasselblad" {
        if model.starts_with("h6d") || model.starts_with("h5d") || model.starts_with("h4d") {
            return Some(0.64);
        }
        if model.starts_with("x1d") || model.starts_with("x2d") || model.starts_with("907x") {
            return Some(0.79);
        }
        return Some(0.79);
    }

    // Fujifilm
    if make == "fujifilm" || model.starts_with("gfx") {
        if model.starts_with("gfx") {
            return Some(0.79);
        }
        if model.starts_with("x-") || model.starts_with("x100") || model.starts_with("x70") {
            return Some(1.5);
        }
    }

    // Canon
    if make == "canon" || model.starts_with("canon eos") || model.starts_with("eos ") {
        let m = model.strip_prefix("canon ").unwrap_or(model);
        if m.starts_with("eos r7")
            || m.starts_with("eos r10")
            || m.starts_with("eos r50")
            || m.starts_with("eos r100")
            || m.starts_with("eos m")
            || m.starts_with("eos 7d")
            || m.starts_with("eos 90d")
            || m.starts_with("eos 80d")
            || m.starts_with("eos 77d")
            || m.starts_with("eos 70d")
            || m.starts_with("eos 60d")
            || m.starts_with("eos rebel")
            || m.starts_with("eos kiss")
        {
            return Some(1.6);
        }
        if m.starts_with("eos-1d mark") {
            return Some(1.3);
        }
        if m.starts_with("eos r")
            || m.starts_with("eos 5d")
            || m.starts_with("eos 6d")
            || m.starts_with("eos-1d x")
            || m.starts_with("eos 1d x")
        {
            return Some(1.0);
        }
        if m.contains("powershot g") {
            return Some(2.7);
        }
    }

    // Nikon
    if make == "nikon" || model.starts_with("nikon ") {
        let m = model.strip_prefix("nikon ").unwrap_or(model);
        if m.starts_with("z 50")
            || m.starts_with("z50")
            || m.starts_with("z 30")
            || m.starts_with("z30")
            || m.starts_with("z fc")
            || m.starts_with("zfc")
            || m.starts_with("d500")
            || m.starts_with("d7") && m.len() >= 5
            || m.starts_with("d5") && m.len() >= 5
            || m.starts_with("d3") && m.len() >= 5
        {
            return Some(1.5);
        }
        if m.starts_with("z ") || m.starts_with("z6") || m.starts_with("z7")
            || m.starts_with("z8") || m.starts_with("z9") || m.starts_with("z5")
            || m.starts_with("zf")
            || m.starts_with("d8") || m.starts_with("d750") || m.starts_with("d780")
            || m.starts_with("d6") || m.starts_with("d5") || m.starts_with("d4")
        {
            return Some(1.0);
        }
        if m.starts_with("coolpix") {
            return Some(5.6);
        }
    }

    // Sony
    if make == "sony" || model.starts_with("ilce-") || model.starts_with("ilme-") {
        if model.starts_with("ilce-7")
            || model.starts_with("ilce-9")
            || model.starts_with("ilce-1")
            || model.starts_with("zv-e1") && !model.starts_with("zv-e10")
            || model.starts_with("ilme-fx3") && !model.starts_with("ilme-fx30")
            || model.starts_with("ilme-fx6")
            || model.starts_with("dsc-rx1")
        {
            return Some(1.0);
        }
        if model.starts_with("ilce-6")
            || model.starts_with("ilce-5")
            || model.starts_with("zv-e10")
            || model.starts_with("ilme-fx30")
            || model.starts_with("nex-")
        {
            return Some(1.5);
        }
        if model.starts_with("dsc-rx100") || model.starts_with("dsc-rx10") || model.starts_with("zv-1") {
            return Some(2.7);
        }
    }

    // Olympus / OM System (Micro Four Thirds)
    if make == "olympus" || model.starts_with("om-") || model.starts_with("e-m") {
        if model.starts_with("tg-") {
            return Some(5.6);
        }
        return Some(2.0);
    }

    // Panasonic Lumix
    if make == "panasonic" {
        if model.starts_with("dc-s") || model.starts_with("s1") || model.starts_with("s5") || model.starts_with("s9") {
            return Some(1.0);
        }
        if model.starts_with("dc-g") || model.starts_with("dmc-g") || model.starts_with("dc-gh") || model.starts_with("dmc-gh") {
            return Some(2.0);
        }
        if model.starts_with("dc-fz1000") || model.starts_with("dmc-fz1000") || model.starts_with("dc-zs") {
            return Some(2.7);
        }
    }

    // Leica
    if make == "leica" {
        if model.contains("sl") || model.contains("m10") || model.contains("m11") || model.contains("q2") || model.contains("q3") {
            return Some(1.0);
        }
        if model.contains("d-lux") {
            return Some(2.2);
        }
        if model.contains("cl") || model.contains("tl") {
            return Some(1.5);
        }
    }

    // Pentax / Ricoh
    if make == "pentax" {
        if model.contains("645") {
            return Some(0.79);
        }
        if model.contains("k-1") {
            return Some(1.0);
        }
        if model.contains("gr ") || model.contains("k-") {
            return Some(1.5);
        }
    }

    // Drones, Phones, Action Cams
    if make == "dji" {
        if model.contains("mavic 3") || model.contains("l2d-20c") {
            return Some(2.0);
        }
        if model.contains("air 2s") || model.contains("air 3") || model.contains("pocket 3") {
            return Some(2.7);
        }
        return Some(3.7);
    }
    if make == "apple" || model.starts_with("iphone") {
        return Some(4.3);
    }
    if make == "samsung" {
        if model.starts_with("nx") {
            return Some(1.5);
        }
        if model.starts_with("sm-") || model.contains("galaxy") {
            return Some(4.3);
        }
    }
    if make == "gopro" || model.starts_with("hero") {
        return Some(5.0);
    }
    if make == "sigma" {
        if model.contains("fp") {
            return Some(1.0);
        }
        return Some(1.5);
    }

    None
}

/// Curated clean-room crop-factor table (140+ major camera bodies across 15 brands).
const BUILTIN_CAMERAS: &[(&str, f32)] = &[
    // Canon Full Frame (1.0)
    ("Canon EOS R1", 1.0),
    ("Canon EOS R3", 1.0),
    ("Canon EOS R5", 1.0),
    ("Canon EOS R5 Mark II", 1.0),
    ("Canon EOS R5 C", 1.0),
    ("Canon EOS R6", 1.0),
    ("Canon EOS R6 Mark II", 1.0),
    ("Canon EOS R8", 1.0),
    ("Canon EOS R", 1.0),
    ("Canon EOS RP", 1.0),
    ("Canon EOS-1D X", 1.0),
    ("Canon EOS-1D X Mark II", 1.0),
    ("Canon EOS-1D X Mark III", 1.0),
    ("Canon EOS 5D", 1.0),
    ("Canon EOS 5D Mark II", 1.0),
    ("Canon EOS 5D Mark III", 1.0),
    ("Canon EOS 5D Mark IV", 1.0),
    ("Canon EOS 5DS", 1.0),
    ("Canon EOS 5DS R", 1.0),
    ("Canon EOS 6D", 1.0),
    ("Canon EOS 6D Mark II", 1.0),
    // Canon APS-H (1.3)
    ("Canon EOS-1D Mark III", 1.3),
    ("Canon EOS-1D Mark IV", 1.3),
    // Canon APS-C (1.6)
    ("Canon EOS R7", 1.6),
    ("Canon EOS R10", 1.6),
    ("Canon EOS R50", 1.6),
    ("Canon EOS R100", 1.6),
    ("Canon EOS 7D", 1.6),
    ("Canon EOS 7D Mark II", 1.6),
    ("Canon EOS 90D", 1.6),
    ("Canon EOS 80D", 1.6),
    ("Canon EOS 77D", 1.6),
    ("Canon EOS 70D", 1.6),
    ("Canon EOS 60D", 1.6),
    ("Canon EOS 850D", 1.6),
    ("Canon EOS 800D", 1.6),
    ("Canon EOS 750D", 1.6),
    ("Canon EOS 700D", 1.6),
    ("Canon EOS 250D", 1.6),
    ("Canon EOS 200D", 1.6),
    ("Canon EOS 2000D", 1.6),
    ("Canon EOS M50", 1.6),
    ("Canon EOS M50 Mark II", 1.6),
    ("Canon EOS M6 Mark II", 1.6),
    ("Canon PowerShot G1 X Mark III", 1.6),
    ("Canon PowerShot G7 X Mark III", 2.7),
    ("Canon PowerShot G7 X Mark II", 2.7),
    ("Canon PowerShot G5 X Mark II", 2.7),

    // Nikon Full Frame FX (1.0)
    ("Nikon Z 9", 1.0),
    ("Nikon Z9", 1.0),
    ("Nikon Z 8", 1.0),
    ("Nikon Z8", 1.0),
    ("Nikon Z 7", 1.0),
    ("Nikon Z 7_2", 1.0),
    ("Nikon Z7 II", 1.0),
    ("Nikon Z 6", 1.0),
    ("Nikon Z 6_2", 1.0),
    ("Nikon Z6 II", 1.0),
    ("Nikon Z6_3", 1.0),
    ("Nikon Z6 III", 1.0),
    ("Nikon Z 5", 1.0),
    ("Nikon Z5", 1.0),
    ("Nikon Z f", 1.0),
    ("Nikon Zf", 1.0),
    ("Nikon D6", 1.0),
    ("Nikon D5", 1.0),
    ("Nikon D4S", 1.0),
    ("Nikon D4", 1.0),
    ("Nikon D850", 1.0),
    ("Nikon D810", 1.0),
    ("Nikon D800", 1.0),
    ("Nikon D800E", 1.0),
    ("Nikon D780", 1.0),
    ("Nikon D750", 1.0),
    ("Nikon D700", 1.0),
    ("Nikon D610", 1.0),
    ("Nikon D600", 1.0),
    ("Nikon Df", 1.0),
    // Nikon APS-C DX (1.5)
    ("Nikon Z 50", 1.5),
    ("Nikon Z50", 1.5),
    ("Nikon Z50_2", 1.5),
    ("Nikon Z 30", 1.5),
    ("Nikon Z30", 1.5),
    ("Nikon Z fc", 1.5),
    ("Nikon D500", 1.5),
    ("Nikon D7500", 1.5),
    ("Nikon D7200", 1.5),
    ("Nikon D7100", 1.5),
    ("Nikon D7000", 1.5),
    ("Nikon D5600", 1.5),
    ("Nikon D5500", 1.5),
    ("Nikon D5300", 1.5),
    ("Nikon D3500", 1.5),
    ("Nikon D3400", 1.5),
    ("Nikon D3300", 1.5),

    // Sony Full Frame (1.0)
    ("Sony ILCE-1", 1.0),
    ("Sony ILCE-1M2", 1.0),
    ("Sony ILCE-9", 1.0),
    ("Sony ILCE-9M2", 1.0),
    ("Sony ILCE-9M3", 1.0),
    ("Sony ILCE-7M4", 1.0),
    ("Sony ILCE-7M3", 1.0),
    ("Sony ILCE-7M2", 1.0),
    ("Sony ILCE-7", 1.0),
    ("Sony ILCE-7RM5", 1.0),
    ("Sony ILCE-7RM4", 1.0),
    ("Sony ILCE-7RM4A", 1.0),
    ("Sony ILCE-7RM3", 1.0),
    ("Sony ILCE-7RM2", 1.0),
    ("Sony ILCE-7SM3", 1.0),
    ("Sony ILCE-7SM2", 1.0),
    ("Sony ILCE-7C", 1.0),
    ("Sony ILCE-7CM2", 1.0),
    ("Sony ILCE-7CR", 1.0),
    ("Sony ZV-E1", 1.0),
    ("Sony ILME-FX3", 1.0),
    ("Sony DSC-RX1RM2", 1.0),
    // Sony APS-C (1.5) & 1-inch (2.7)
    ("Sony ILCE-6700", 1.5),
    ("Sony ILCE-6600", 1.5),
    ("Sony ILCE-6500", 1.5),
    ("Sony ILCE-6400", 1.5),
    ("Sony ILCE-6300", 1.5),
    ("Sony ILCE-6100", 1.5),
    ("Sony ILCE-6000", 1.5),
    ("Sony ZV-E10", 1.5),
    ("Sony ZV-E10M2", 1.5),
    ("Sony ILME-FX30", 1.5),
    ("Sony DSC-RX100M7", 2.7),
    ("Sony DSC-RX100M6", 2.7),
    ("Sony DSC-RX100M5A", 2.7),
    ("Sony DSC-RX10M4", 2.7),
    ("Sony ZV-1", 2.7),
    ("Sony ZV-1M2", 2.7),

    // Fujifilm Medium Format (0.79) & APS-C (1.5)
    ("Fujifilm GFX100 II", 0.79),
    ("Fujifilm GFX100", 0.79),
    ("Fujifilm GFX100S II", 0.79),
    ("Fujifilm GFX100S", 0.79),
    ("Fujifilm GFX50S II", 0.79),
    ("Fujifilm GFX 50S", 0.79),
    ("Fujifilm GFX 50R", 0.79),
    ("Fujifilm X-H2", 1.5),
    ("Fujifilm X-H2S", 1.5),
    ("Fujifilm X-H1", 1.5),
    ("Fujifilm X-T5", 1.5),
    ("Fujifilm X-T4", 1.5),
    ("Fujifilm X-T3", 1.5),
    ("Fujifilm X-T2", 1.5),
    ("Fujifilm X-T50", 1.5),
    ("Fujifilm X-T30 II", 1.5),
    ("Fujifilm X-T30", 1.5),
    ("Fujifilm X-Pro3", 1.5),
    ("Fujifilm X-Pro2", 1.5),
    ("Fujifilm X-E4", 1.5),
    ("Fujifilm X-S20", 1.5),
    ("Fujifilm X-S10", 1.5),
    ("Fujifilm X-M5", 1.5),
    ("Fujifilm X100VI", 1.5),
    ("Fujifilm X100V", 1.5),
    ("Fujifilm X100F", 1.5),

    // Olympus / OM System (2.0)
    ("Olympus OM-1", 2.0),
    ("Olympus OM-1 Mark II", 2.0),
    ("Olympus OM-5", 2.0),
    ("Olympus E-M1X", 2.0),
    ("Olympus E-M1MarkIII", 2.0),
    ("Olympus E-M1MarkII", 2.0),
    ("Olympus E-M5MarkIII", 2.0),
    ("Olympus E-M5MarkII", 2.0),
    ("Olympus E-M10MarkIV", 2.0),
    ("Olympus PEN-F", 2.0),
    ("Olympus TG-7", 5.6),
    ("Olympus TG-6", 5.6),

    // Panasonic Full Frame (1.0) & MFT (2.0)
    ("Panasonic DC-S1", 1.0),
    ("Panasonic DC-S1R", 1.0),
    ("Panasonic DC-S1H", 1.0),
    ("Panasonic DC-S5", 1.0),
    ("Panasonic DC-S5M2", 1.0),
    ("Panasonic DC-S5M2X", 1.0),
    ("Panasonic DC-S9", 1.0),
    ("Panasonic DC-GH7", 2.0),
    ("Panasonic DC-GH6", 2.0),
    ("Panasonic DC-GH5", 2.0),
    ("Panasonic DC-GH5M2", 2.0),
    ("Panasonic DC-GH5S", 2.0),
    ("Panasonic DC-G9", 2.0),
    ("Panasonic DC-G9M2", 2.0),
    ("Panasonic DC-G95", 2.0),
    ("Panasonic DMC-GX85", 2.0),
    ("Panasonic DC-LX100M2", 2.2),

    // Leica
    ("Leica M11", 1.0),
    ("Leica M11-P", 1.0),
    ("Leica M11 Monochrom", 1.0),
    ("Leica M10", 1.0),
    ("Leica M10-R", 1.0),
    ("Leica SL3", 1.0),
    ("Leica SL2", 1.0),
    ("Leica SL2-S", 1.0),
    ("Leica Q3", 1.0),
    ("Leica Q3 43", 1.0),
    ("Leica Q2", 1.0),
    ("Leica CL", 1.5),
    ("Leica D-Lux 8", 2.2),
    ("Leica D-Lux 7", 2.2),
    ("Leica S3", 0.8),

    // Pentax / Ricoh
    ("Pentax K-1", 1.0),
    ("Pentax K-1 Mark II", 1.0),
    ("Pentax K-3 Mark III", 1.5),
    ("Pentax K-3 II", 1.5),
    ("Pentax KP", 1.5),
    ("Pentax K-70", 1.5),
    ("Pentax 645Z", 0.79),
    ("Pentax GR III", 1.5),
    ("Pentax GR IIIx", 1.5),
    ("Ricoh GR III", 1.5),
    ("Ricoh GR IIIx", 1.5),

    // Hasselblad & Phase One
    ("Hasselblad X2D 100C", 0.79),
    ("Hasselblad X1D II 50C", 0.79),
    ("Hasselblad X1D-50c", 0.79),
    ("Hasselblad 907X 100C", 0.79),
    ("Hasselblad H6D-100c", 0.64),
    ("Phase One IQ4 150MP", 0.64),
    ("Phase One IQ4 100MP", 0.64),
    ("Phase One IQ3 100MP", 0.64),
    ("Phase One IQ3 50MP", 0.79),

    // DJI
    ("DJI Mavic 3", 2.0),
    ("DJI Mavic 3 Pro", 2.0),
    ("DJI Mavic 3 Classic", 2.0),
    ("DJI L2D-20c", 2.0),
    ("DJI Air 3", 2.7),
    ("DJI Air 3S", 2.7),
    ("DJI Air 2S", 2.7),
    ("DJI FC3411", 2.7),
    ("DJI Mini 4 Pro", 3.7),
    ("DJI Mini 3 Pro", 3.7),
    ("DJI FC3582", 3.7),
    ("DJI Osmo Pocket 3", 2.7),

    // Apple iPhone
    ("Apple iPhone 16 Pro Max", 3.55),
    ("Apple iPhone 16 Pro", 3.55),
    ("Apple iPhone 16", 4.3),
    ("Apple iPhone 15 Pro Max", 3.55),
    ("Apple iPhone 15 Pro", 3.55),
    ("Apple iPhone 15", 4.3),
    ("Apple iPhone 14 Pro Max", 3.55),
    ("Apple iPhone 14 Pro", 3.55),
    ("Apple iPhone 13 Pro", 4.5),
    ("Apple iPhone 13", 4.5),

    // Samsung
    ("Samsung SM-S928B", 3.6),
    ("Samsung SM-S918B", 3.6),
    ("Samsung Galaxy S24 Ultra", 3.6),
    ("Samsung Galaxy S23 Ultra", 3.6),
    ("Samsung NX1", 1.5),

    // GoPro & Sigma
    ("GoPro HERO13 Black", 4.8),
    ("GoPro HERO12 Black", 4.8),
    ("GoPro HERO11 Black", 4.8),
    ("GoPro HERO10 Black", 5.6),
    ("GoPro HERO9 Black", 5.6),
    ("Sigma fp", 1.0),
    ("Sigma fp L", 1.0),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lookup_known_bodies_and_deduped_make() {
        assert_eq!(lookup_crop_factor("Canon", "Canon EOS R5"), Some(1.0));
        assert_eq!(lookup_crop_factor("Canon", "EOS R7"), Some(1.6));
        assert_eq!(lookup_crop_factor("NIKON CORPORATION", "NIKON Z 8"), Some(1.0));
        assert_eq!(lookup_crop_factor("SONY", "ILCE-7M4"), Some(1.0));
        assert_eq!(lookup_crop_factor("SONY", "ILCE-6700"), Some(1.5));
        assert_eq!(lookup_crop_factor("FUJIFILM", "GFX100S"), Some(0.79));
        assert_eq!(lookup_crop_factor("FUJIFILM", "X-T5"), Some(1.5));
        assert_eq!(lookup_crop_factor("OM Digital Solutions", "OM-1"), Some(2.0));
        assert_eq!(lookup_crop_factor("Hasselblad", "X2D 100C"), Some(0.79));
        assert_eq!(lookup_crop_factor("DJI", "L2D-20c"), Some(2.0));
    }

    #[test]
    fn fallback_handles_unlisted_models() {
        assert_eq!(lookup_crop_factor("SONY", "ILCE-7M99"), Some(1.0));
        assert_eq!(lookup_crop_factor("SONY", "ILCE-6999"), Some(1.5));
        assert_eq!(lookup_crop_factor("FUJIFILM", "X-T99"), Some(1.5));
        assert_eq!(lookup_crop_factor("FUJIFILM", "GFX200"), Some(0.79));
        assert_eq!(lookup_crop_factor("UnknownVendor", "MysteryCam"), None);
    }

    #[test]
    fn custom_cameras_txt_overrides() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("cameras.txt");
        std::fs::write(
            &file,
            "# Custom cameras\nCustomBrand SuperCam = 1.25\nCanon EOS R5 = 1.01 ; override\n",
        )
        .unwrap();
        let db = CameraDb::from_file(&file).unwrap();
        assert_eq!(db.lookup("CustomBrand", "SuperCam"), Some(1.25));
        assert_eq!(db.lookup("Canon", "Canon EOS R5"), Some(1.01));
    }
}
