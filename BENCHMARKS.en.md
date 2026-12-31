> **Language / Язык:** [Русский](BENCHMARKS.md) · **English** &nbsp;|&nbsp; [README](README.en.md) · [Changelog](CHANGELOG.en.md)

# GeoRustSetter Benchmarks

Every performance claim in [README.en.md](README.en.md) and [CHANGELOG.en.md](CHANGELOG.en.md) is measured directly on real local hardware against a generated **6.26 GiB (1,295-file)** multi-format photography corpus and saved verbatim to [benchmarks/results.json](benchmarks/results.json).

---

## 1. Test Machine & Baselines

| Parameter | Verified Value |
| :--- | :--- |
| **Timestamp (UTC)** | `2026-12-31T12:32:26Z` |
| **CPU** | 12th Gen Intel Core i5-12450H (8 physical cores / 12 logical threads) |
| **RAM** | `31.7 GiB` (`33,251,192 KB` visible) |
| **Storage** | `YMTC PC300-512GB-B` NVMe SSD |
| **OS** | Windows 11 Pro x64 (`10.0.26300`) |
| **Build Profile** | Rust `--release` (`opt-level = 3`, `lto = "thin"`, `codegen-units = 1`, `strip = "symbols"`) |
| **Legacy Baseline** | Locally installed GeoSetter 3.5.3 bundled **`ExifTool 10.96`** (`C:\Program Files (x86)\GeoSetter\tools\exiftool.exe`) |
| **Modern Baseline** | Locally installed **`ExifTool 13.72`** (cold batch, `-stay_open` 1-worker, and `-stay_open` 4-worker pool) |
| **Online Geocoder Probe** | Live HTTPS requests to `https://nominatim.openstreetmap.org/reverse` (3 global coordinates, HTTP 200) |
| **Full Suite Wall Time** | `166.7 s` (`166,651 ms`) |

---

## 2. Benchmark Corpus (`benchmarks/corpus/`)

Generated deterministically in `30.59 s` with realistic high-entropy image data, embedded Canon `MakerNotes`, IFD1 thumbnails (and deliberate no-IFD1 worst-case 50 MP JPEGs), multi-IFD DNG RAWs, 4K RGB PNGs, 1080p ISO BMFF MP4 clips, Cyrillic Windows folder trees, RAW↔JPEG buddy pairs, and 50,000 1 Hz GPX trackpoints. Source manifest: [benchmarks/corpus/corpus_manifest.json](benchmarks/corpus/corpus_manifest.json).

| Directory | Files | Total Size | Avg File Size | Details | `ExifTool 13.72 -validate` |
| :--- | ---: | ---: | ---: | :--- | :---: |
| `heavy_jpegs/` | 100 | `1,247.72 MiB` | `12.48 MiB` | 24 MP (`6000×4000`), Canon MakerNotes, IFD1 thumb, IPTC + XMP | `0 0 0` |
| `ultra_jpegs/` | 20 | `565.93 MiB` | `28.30 MiB` | 50 MP (`8688×5792`), **no IFD1** (forces full decode) | `0 0 0` |
| `heavy_raws/` | 100 | `2,828.57 MiB` | `28.29 MiB` | Multi-IFD DNG (`640px` + `4K` previews + 24 MiB CFA strip) | `0 0 0` |
| `heavy_pngs/` | 50 | `900.64 MiB` | `18.01 MiB` | 4K (`3840×2160`) high-entropy RGB PNGs | `0 0 0` |
| `heavy_mp4s/` | 20 | `200.01 MiB` | `10.00 MiB` | 1080p ISO BMFF MP4 video clips | `0 0 0` |
| `flat_tree/` | 1,000 | `667.74 MiB` | `0.67 MiB` | Mixed JPEGs + DNGs in 10 nested Cyrillic dirs (`Поездка_Алтай\кадр 001.jpg`) + 200 buddy pairs | `0 0 0` |
| `tracks/` | 5 | `4.87 MiB` | `0.97 MiB` | 5 × GPX 1.1 tracks (`50,000` 1 Hz trackpoints total) | — |
| **Total** | **1,295** | **`6,415.48 MiB` (`6.26 GiB`)** | — | **6/6 media format samples zero errors, zero warnings, zero minor** | **`0 0 0`** |

---

## 3. GeoSetter 3.5.3 Empirical Tag Contract

Verified live against GeoSetter 3.5.3's bundled `ExifTool 10.96` and `.ExifTool_config`:

| Check | Result | Verification Detail |
| :--- | :---: | :--- |
| GeoRustSetter → GeoSetter `XMP-geosetter:ForeignKeys` | **PASS** | GeoSetter 10.96 read back `geonames:2659994` |
| GeoRustSetter → GeoSetter GPS coordinates | **PASS** | Exact coordinate round-trip verified |
| GeoRustSetter → GeoSetter `MakerNotes` integrity | **PASS** | `Canon:OwnerName = "GeoRustSetter Bench 001"` preserved intact |
| GeoSetter → GeoRustSetter `XMP-geosetter:ForeignKeys` | **PASS** | GeoRustSetter read back `["geosetter_roundtrip_key_42"]` |
| `ExifTool 13.72 -validate` on round-trip file | **`0 0 0`** | 0 errors, 0 warnings, 0 minor warnings |

---

## 4. B1 — Cold Metadata Scanning & Thumbnail Generation

### B1a. Cold Scan: 220 Heavy Files (`4,642.22 MiB` / `4.53 GiB`)
*(100 × 24 MP JPEG + 20 × 50 MP JPEG + 100 × 28 MiB DNG)*

| Engine | Wall Time | Throughput | Effective Scan Rate | Warnings | Speedup |
| :--- | ---: | ---: | ---: | ---: | ---: |
| GeoSetter ExifTool 10.96 (cold batch) | `1,535.19 ms` | `143.3 files/s` | `3,023.9 MB/s` | 0 | `1.0×` |
| ExifTool 13.72 (cold batch) | `1,644.11 ms` | `133.8 files/s` | `2,823.6 MB/s` | 0 | `0.9×` |
| ExifTool 13.72 (`-stay_open` warm) | `1,505.73 ms` | `146.1 files/s` | `3,083.0 MB/s` | 0 | `1.0×` |
| **GeoRustSetter (12-thread header-only `nom-exif`)** | **`9.22 ms`** | **`23,853.9 files/s`** | **`503,342.2 MB/s`** | **0** | **`166.5×`** vs 10.96 (`163.3×` vs 13.72 warm) |

### B1b. Cold Scan: 1,000 Recursive Cyrillic Files (`667.74 MiB`)

| Engine | Wall Time | Throughput | Effective Scan Rate | Warnings | Speedup |
| :--- | ---: | ---: | ---: | ---: | ---: |
| GeoSetter ExifTool 10.96 (cold batch) | `4,741.53 ms` | `210.9 files/s` | `140.8 MB/s` | 0 | `1.0×` |
| ExifTool 13.72 (cold batch) | `6,236.56 ms` | `160.3 files/s` | `107.1 MB/s` | 0 | `0.8×` |
| ExifTool 13.72 (`-stay_open` warm) | `6,104.79 ms` | `163.8 files/s` | `109.4 MB/s` | 0 | `0.8×` |
| **GeoRustSetter (12-thread header-only `nom-exif`)** | **`37.76 ms`** | **`26,482.6 files/s`** | **`17,683.4 MB/s`** | **0** | **`125.6×`** vs 10.96 (`161.7×` vs 13.72 warm) |

### B1c. Thumbnail Pipeline: 220 Heavy Files (Grid `320px` & Preview `1920px`)

| Pipeline Mode | Files | Wall Time | Throughput | Source Breakdown | Speedup vs 1T |
| :--- | ---: | ---: | ---: | :--- | ---: |
| Single-thread full decode baseline (all 220) | 220 | `45,510.83 ms` | `4.8 thumbs/s` | 220 full decode *(24MP: `24.42 s`, 50MP: `10.01 s`, DNG: `11.08 s`)* | `1.0×` |
| **GeoRustSetter 12T Cold Grid (`320px`)** | **220** | **`1,221.96 ms`** | **`180.0 thumbs/s`** | 100 IFD1 + 100 RAW preview + 20 full decode (0 failed) | **`37.2×`** |
| &nbsp;&nbsp;↳ `heavy_jpegs` (24 MP, IFD1 peek) | 100 | `14.10 ms` | `7,093.7 thumbs/s` | 100 IFD1 | `1,732.6×` |
| &nbsp;&nbsp;↳ `heavy_raws` (28 MiB DNG, embedded preview) | 100 | `51.26 ms` | `1,950.7 thumbs/s` | 100 RAW preview | `216.1×` |
| &nbsp;&nbsp;↳ `ultra_jpegs` (50 MP, no IFD1, AVX2 decode) | 20 | `837.73 ms` | `23.9 thumbs/s` | 20 full decode | `11.9×` |
| **GeoRustSetter 12T Cold Preview (`1920px`)** | **220** | **`7,983.30 ms`** | **`27.6 thumbs/s`** | 100 RAW preview + 120 full decode | `5.7×` |
| **GeoRustSetter Warm `redb` Disk Cache (`320px`)** | **220** | **`6.52 ms`** | **`33,742.8 thumbs/s`** | 220 disk cache hits | **`6,980.3×`** |
| **GeoRustSetter Warm RAM LRU Cache (`320px`)** | **220** | **`4.03 ms`** | **`54,554.0 thumbs/s`** | 220 RAM hits | **`11,285.4×`** |

---

## 5. B2 — Rapid 1920px Lightbox Scrubbing (100 Heavy Files)

*(Mixed 100-file sequence: 40 × 24 MP JPEG + 20 × 50 MP JPEG + 40 × 28 MiB DNG)*

| Mode | Total Wall Time | Sustained FPS | Min | p50 | p95 | p99 | Max |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Cold sequential (single-shot) | `21,092.71 ms` | `4.74 FPS` | `112.15 ms` | `226.33 ms` | `362.07 ms` | `366.02 ms` | `368.86 ms` |
| &nbsp;&nbsp;↳ 24 MP JPEG (n=40) | `9,243.85 ms` | `4.33 FPS` | `220.69 ms` | `230.99 ms` | `242.18 ms` | `246.66 ms` | `246.66 ms` |
| &nbsp;&nbsp;↳ 50 MP JPEG (n=20) | `7,156.06 ms` | `2.79 FPS` | `345.99 ms` | `357.86 ms` | `366.02 ms` | `368.86 ms` | `368.86 ms` |
| &nbsp;&nbsp;↳ 28 MiB DNG 4K preview (n=40) | `4,692.61 ms` | `8.52 FPS` | `112.15 ms` | `117.58 ms` | `121.25 ms` | `121.93 ms` | `121.93 ms` |
| **Cold 12T Parallel Prewarm** | **`3,894.99 ms`** | **`25.67 FPS`** | — | `38.95 ms` *(mean)* | — | — | — |
| **Warm `redb` Disk Cache** | **`64.53 ms`** | **`1,549.6 FPS`** | `0.50 ms` | **`0.62 ms`** | **`0.78 ms`** | **`1.07 ms`** | `1.14 ms` |
| **Warm RAM LRU Cache** | **`1.97 ms`** | **`50,727.9 FPS`** | `0.017 ms` | **`0.018 ms`** | **`0.027 ms`** | **`0.031 ms`** | `0.082 ms` |

---

## 6. B3 — Warm Catalog Reopen & 10,000-Photo Spatial Index

*(SQLite WAL + R-Tree spatial index)*

| Operation | Scale | Wall Time | Result / Comparison |
| :--- | ---: | ---: | :--- |
| Cold scan + SQLite bulk upsert | 1,000 files | `38.14 ms` + `18.97 ms` | Initial indexing of `flat_tree` |
| **Warm folder reopen total** | **1,000 files** | **`4.11 ms`** | `walk+stat 1.77 ms` + `delta 0.38 ms` + `query 1.96 ms` (**`1,154.4×`** vs ET 10.96 rescan) |
| Multi-facet filter (`180` hits) | 1,000 files | `0.37 ms` | Combined GPS + camera + text filter |
| R-Tree nearby 50 km (`140` hits) | 1,000 files | `0.97 ms` | Bounding box + Haversine exact filter |
| Bulk upsert | 10,000 photos | `213.65 ms` | Full catalog ingest |
| **Warm delta check** | **10,000 photos** | **`2.46 ms`** | Unchanged `mtime + size` skip |
| **Warm folder reload** | **10,000 photos** | **`16.40 ms`** | Full folder query back to UI |
| Multi-facet filter (`1,000` hits) | 10,000 photos | `2.10 ms` | Indexed SQLite query |
| R-Tree viewport bbox (`850` hits) | 10,000 photos | `2.84 ms` | Map pin viewport query |
| R-Tree nearby 50 km (`150` hits) | 10,000 photos | `6.83 ms` | Radius search across 10k records |

---

## 7. B4 — Batch Metadata Writing (JPEG, DNG RAW, PNG, MP4)

Every test writes a complete real-world payload: **GPS lat/lon/alt + Heading + 5 IPTC/XMP location fields + 3 keywords + GeoSetter `ForeignKeys`**, then verifies untouched pixel/media streams and runs `ExifTool 13.72 -validate`.

### B4a. 100 × 24 MP JPEGs (`1,247.8 MiB`, Canon `MakerNotes` Preserved)

| Engine | Files | Wall Time | Files/s | Disk Written | Write Speed | Pixels Identical | `ET 13.72 -validate` | Speedup vs 10.96 Batch |
| :--- | ---: | ---: | ---: | ---: | ---: | :---: | :---: | ---: |
| GeoSetter ExifTool 10.96 *(per-file spawn, n=10 measured)* | 10 *(100 proj.)* | `4,447.29 ms` *(`44,472.9 ms` proj.)* | `2.25` | `124.5 MiB` *(n=10)* | `28.0 MB/s` | — | — | `0.12×` |
| GeoSetter ExifTool 10.96 (cold batch) | 100 | `5,286.21 ms` | `18.92` | `1,247.87 MiB` | `236.1 MB/s` | — | — | `1.0×` |
| ExifTool 13.72 (`-stay_open`, 1 worker) | 100 | `4,962.93 ms` | `20.15` | `1,247.85 MiB` | `251.4 MB/s` | — | — | `1.1×` |
| ExifTool 13.72 (`-stay_open`, 4-worker pool) | 100 | `1,847.31 ms` | `54.13` | `1,247.85 MiB` | `675.5 MB/s` | — | — | `2.9×` |
| **GeoRustSetter `SurgicalSegmentSplice` (12T Rust)** | **100** | **`593.49 ms`** | **`168.50`** | `1,247.79 MiB` | **`2,102.5 MB/s`** | **`100/100`** | **`5/5` = `0 0 0`** | **`8.9×`** (`74.9×` vs per-file) |
| **GeoRustSetter `InPlaceXmpIfFits` (12T Rust)** | **100** | **`434.86 ms`** | **`229.96`** | **`1.32 MiB`** (**`946×` less**) | `3.0 MB/s` | **`100/100`** | **`3/3` = `0 0 0`** | **`12.2×`** (`102.3×` vs per-file) |

### B4b. 100 × 28 MiB DNG RAWs (`2,828.6 MiB`)

| Engine | Files | Wall Time | Files/s | Disk Written | `ET 13.72 -validate` | Speedup / SSD Wear |
| :--- | ---: | ---: | ---: | ---: | :---: | :--- |
| GeoSetter ExifTool 10.96 (embedded DNG batch) | 100 | `7,900.37 ms` | `12.66` | `2,828.99 MiB` | — | `1.0×` baseline |
| GeoRustSetter optional embedded `ExifTool 13.72` (4-worker pool) | 100 | `6,420.50 ms` | `15.58` | `2,828.97 MiB` | `0 0 0` | `1.23×` (when direct RAW embed is requested) |
| **GeoRustSetter `.xmp` Sidecar (12T pure Rust)** | **100** | **`62.84 ms`** | **`1,591.30`** | **`0.123 MiB`** | — *(0 RAW bytes touched)* | **`125.7×` faster · `23,049×` less NVMe wear** |

### B4c. 50 × 4K RGB PNGs (`900.6 MiB`)

| Engine | Files | Wall Time | Files/s | Disk Written | Write Speed | `IDAT` Identical | `ET 13.72 -validate` | Speedup |
| :--- | ---: | ---: | ---: | ---: | ---: | :---: | :---: | ---: |
| GeoSetter ExifTool 10.96 (cold batch) | 50 | `3,145.21 ms` | `15.90` | `900.74 MiB` | `286.4 MB/s` | — | — | `1.0×` |
| ExifTool 13.72 (`-stay_open`, 1 worker) | 50 | `2,861.14 ms` | `17.48` | `900.73 MiB` | `314.8 MB/s` | — | — | `1.1×` |
| **GeoRustSetter Lossless PNG Writer (12T Rust)** | **50** | **`223.21 ms`** | **`224.00`** | `900.72 MiB` | **`4,035.2 MB/s`** | **`50/50`** | **`3/3` = `0 0 0`** | **`14.1×`** vs 10.96 (`12.8×` vs 13.72) |

### B4d. 20 × 10 MiB 1080p MP4 Clips (`200.0 MiB`)

| Engine | Files | Wall Time | Files/s | Disk Written | `mdat` Identical | `ET 13.72 -validate` | Speedup / SSD Wear |
| :--- | ---: | ---: | ---: | ---: | :---: | :---: | :--- |
| GeoSetter ExifTool 10.96 (cold batch) | 20 | `1,051.95 ms` | `19.01` | `200.07 MiB` | — | — | `1.0×` baseline |
| ExifTool 13.72 (`-stay_open`, 1 worker) | 20 | `924.18 ms` | `21.64` | `200.08 MiB` | — | — | `1.14×` |
| **GeoRustSetter Pure-Rust Lossless MP4 Writer (12T)** | **20** | **`97.36 ms`** | **`205.43`** | **`0.040 MiB`** | **`20/20`** | **`2/2` = `0 0 0`** | **`10.8×`** vs 10.96 (`9.5×` vs 13.72) · **`5,017×` less NVMe wear** |

---

## 8. B5 — GPX Track Parsing, Synchronization & 50,000-Pin Clustering

| Operation | Workload | Wall Time | Rate / Output | Legacy Context |
| :--- | :--- | ---: | :--- | :--- |
| GPX 1.1 parse | 5 files, `50,000` 1 Hz points | **`7.89 ms`** | `6.33M pts/s` | GeoSetter hard cap: `MaxVisiblePoints = 2,500` |
| Douglas-Peucker simplification | `50,000 → 565` points | **`1.85 ms`** | `88.5×` point reduction | Keeps full shape at 120 FPS |
| Timestamp photo sync | `1,000` photos vs `50,000` pts | **`0.55 ms`** | `1.80M photos/s` (`1,000/1,000` matched) | Exact 1 Hz alignment (`0` interpolated) |
| Viewport clustering (zoom 3) | `50,000` pins | **`0.66 ms`** | `5` clusters | **20×** above GeoSetter's cap in `<1 ms` |
| Viewport clustering (zoom 8) | `50,000` pins | **`0.60 ms`** | `8` clusters | Instant zoom response |

---

## 9. B6 — Offline Reverse Geocoding, SRTM3 Elevation & Parallel Buddy Sync

| Operation | Engine / Dataset | Wall Time | Latency / Throughput | Notes |
| :--- | :--- | ---: | ---: | :--- |
| Build `.grsgeo` spatial index | 70,308 GeoNames cities (`5.14 MiB` cache) | `41.74 ms` | One-time build | Cold `.grsgeo` load: **`16.29 ms`** |
| **Offline reverse geocode (200 worldwide coords)** | **3D ECEF KD-tree (sequential)** | **`0.061 ms`** | **`0.30 µs/query`** | `200/200` hits across 10 continents/regions |
| Offline reverse geocode (200 coords, 12T batch) | 3D ECEF KD-tree (`rayon`) | `0.095 ms` | `0.47 µs/query` | Thread wakeup exceeds 61 µs work at `n=200` |
| Online reverse geocode probe (3 live calls) | `nominatim.openstreetmap.org` (HTTP 200) | `349.27 ms` (n=3) | **`116.42 ms/query`** avg | `151.99 / 98.31 / 98.97 ms`; public 1 req/s cap ≈ `200 s` for 200 coords |
| **Offline SRTM3 elevation (200 coords)** | **`mmap` `.hgt` tiles** | **`0.012 ms`** | **`0.059 µs/query`** | Zero network I/O |
| GeoNames elevation fallback (200 coords) | In-memory city elevation | `0.073 ms` | `0.37 µs/query` | Automatic fallback when SRTM tile absent |
| **Parallel RAW ↔ JPEG Buddy Sync** | **200 pairs across 5 Cyrillic folders** | **`1,125.71 ms`** | **`177.7 pairs/s`** | `200/200` matched & updated, `0` failed |

---

## 10. Honest Measurement Notes

1. **Windows Defender (`WdFilter.sys`) and `InPlaceXmpIfFits`:** In this final run, `InPlaceXmpIfFits` finished in **`434.86 ms`** vs **`593.49 ms`** for `SurgicalSegmentSplice` while writing **`946×` less data** to the NVMe (`1.32 MiB` vs `1,247.79 MiB`). Note that on Windows 11 with real-time protection active, `WdFilter.sys` scans each modified 12.5 MB file synchronously on `CloseHandle`; in earlier runs on freshly copied Temp files, Defender added ~100–150 ms of wall-time variance to in-place writes even though actual disk wear stayed `946×` lower.
2. **Per-File ExifTool Projection:** `GeoSetter ExifTool 10.96 (per-file cold spawn)` was measured over `n=10` individual spawns (`4,447.29 ms`, `2.25 files/s`) and linearly projected to `100` files (`44,472.91 ms`) to avoid stalling the suite for 45 seconds. All other rows in B1–B6 are 100% directly measured on the full batch size.
3. **Sequential vs Parallel KD-Tree at `n=200`:** Because resolving 200 coordinates in a cache-resident KD-tree takes only `60.9 µs` on a single core, dispatching across 12 `rayon` threads takes `94.6 µs` due to thread wakeup overhead. Parallel batching wins automatically once batches grow into the thousands.
4. **B5 Exact 1 Hz Timestamps:** The generated 1 Hz GPX tracks align to exact 1-second EXIF capture timestamps (`photos_matched = 1,000`, `photos_interpolated = 0`). Interpolation math is verified separately in unit tests.
5. **Live Online Geocoder Probes:** Nominatim was probed live across 3 coordinates (Lausanne `151.99 ms`, Tokyo `98.31 ms`, Sydney `98.97 ms`) to respect public rate limits rather than hammering 200 requests. Under Nominatim's 1 req/s usage policy, 200 queries take ~200 seconds; under GeoSetter's shared GeoNames account, bulk batches hit the 1,000 credits/hour quota wall.

---

## 11. Reproduce Locally

```powershell
# 1. Build the release CLI binary
cargo build --release -p grs-cli

# 2. Generate the 6.26 GiB / 1,295-file benchmark corpus
.\target\release\georustsetter.exe bench-corpus --out benchmarks\corpus --force

# 3. Run the full B1–B6 head-to-head benchmark suite
.\target\release\georustsetter.exe bench-run --corpus benchmarks\corpus --out benchmarks\results.json
```
