<h1 align="center">GeoRustSetter</h1>

<p align="center">
  Fast 64-bit native Rust photo &amp; video geotagger for Windows — no catalog imports, pixel re-encoding, subscriptions, or API caps.
</p>

<p align="center">
  <a href="https://github.com/klanva/GeoRustSetter">Русский</a> ·
  <strong>English</strong>
</p>

<p align="center">
  <a href="https://github.com/klanva/GeoRustSetter/releases/latest"><strong>Download Windows x64</strong></a> ·
  <a href="BENCHMARKS.md">Benchmarks</a> ·
  <a href="CHANGELOG.md">Changelog</a>
</p>

<p align="center">
  <a href="CHANGELOG.md"><img src="https://img.shields.io/badge/version-0.1.0-0EA5E9?style=flat-square" alt="Version 0.1.0"></a>
  <a href="../../LICENSE"><img src="https://img.shields.io/badge/license-MIT-10B981?style=flat-square" alt="MIT"></a>
  <a href="https://github.com/klanva/GeoRustSetter/releases/latest"><img src="https://img.shields.io/badge/Windows-x64-0369A1?style=flat-square" alt="Windows x64"></a>
  <a href="BENCHMARKS.md"><img src="https://img.shields.io/badge/ExifTool%2013.72%20Validate-0%20%2F%200%20%2F%200-10B981?style=flat-square" alt="ExifTool Validate 0/0/0"></a>
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="../assets/screenshot-darkroom.png">
    <source media="(prefers-color-scheme: light)" srcset="../assets/screenshot-daylight.png">
    <img alt="GeoRustSetter Desktop — Darkroom and Daylight themes" src="../assets/screenshot-darkroom.png" width="960">
  </picture>
</p>

## Features

* **Pure native Rust desktop app:** instant startup and low memory footprint, with zero WebView2, browser engine, or background Perl processes. Drop any photo folder straight onto the `.exe` to open it.
* **Classic GeoSetter map clarity:** displays all geotagged shots simultaneously by default (plus one-click clustering for 50,000+ archives), 4 zero-API-key basemaps (*Satellite*, *OSM*, *Dark OSM*, *Topo*), bi-directional hover highlight, and a live camera FOV azimuth cone.
* **Fast geotagging ergonomics:** drag photos from the grid onto the map, click-to-tag, one-click clipboard Smart Paste (decimal, DMS, Google Maps / OpenStreetMap URLs), saved SQLite Favorites for 1-click batch tagging, and full arrow-key keyboard navigation.
* **Lossless multi-format writing:** JPEG, PNG, MP4/MOV, and 10 RAW formats (`DNG`, `CR2`, `CR3`, `NEF`, `ARW`, `RAF`, `ORF`, `RW2`, `PEF`, `TIFF`). Image and video payloads remain 100% byte-identical; camera `MakerNotes`, Lightroom `crs:*` edits, and GeoSetter `ForeignKeys` are preserved intact.
* **Tracks & offline geocoding:** synchronize with `GPX`, `KML`, `KMZ`, `FIT`, and `NMEA` tracks (50,000+ points, camera clock offset, heading derivation), resolve city/state/country offline across 70,308 cities (`< 1 µs/photo`), and look up local SRTM3 `.hgt` elevations.
* **Full EXIF / IPTC / XMP inspector & safety:** highlighted GPS and unsaved fields, one-click Clear GPS or Privacy Scrub All Location, Keep File Date (`preserve_mtime`), atomic writes without `_original` clutter, persistent Undo/Redo (`Ctrl+Z` / `Ctrl+Y`), built-in `RU / EN` switch, and WCAG AA `Darkroom`, `Daylight`, `OLED`, and custom JSON themes.

## Benchmarks

Measured on Intel Core i5-12450H (8C/12T), 31.7 GiB RAM, NVMe, Windows 11 x64 across **1,295 files (6.26 GiB, 6 formats)**. Full B1–B6 methodology and reproduction steps live in [BENCHMARKS.md](BENCHMARKS.md) and [benchmarks/results.json](../../benchmarks/results.json).

| Scenario | Before (GeoSetter 10.96 / 1T / Online) | After (GeoRustSetter) | Gain |
| :--- | :--- | :--- | :--- |
| Scan 220 heavy photos (`4.53 GiB`) | `1,535.2 ms` | **`9.22 ms`** (`23,854 files/s`) | **`166.5×` faster** |
| Scan 1,000 recursive Cyrillic photos | `4,741.5 ms` | **`37.76 ms`** (reopen **`4.11 ms`**) | **`125.6×`** / **`1,154×`** |
| Generate 220 heavy grid thumbnails | `45,510.8 ms` (1 thread) | **`1,222.0 ms`** cold / **`6.52 ms`** cached | **`37.2×`** / **`6,980×`** |
| Scrub 100 heavy 1920px previews | `226.3 ms` p50 | **`0.62 ms`** disk (`1,550 FPS`) | **< 1 ms/frame** |
| Batch tag 100 × 24 MP JPEGs | `5,286.2 ms` (`1,248 MiB` written) | **`434.9 ms`** (`1.32 MiB` in-place) | **`12.2×`** · **`946×` less SSD wear** |
| Batch tag 100 × 28 MiB DNG RAWs | `7,900.4 ms` (`2,829 MiB` written) | **`62.84 ms`** (`0.123 MiB` `.xmp`) | **`125.7×`** · **`23,049×` less SSD wear** |
| Batch tag 50 × 4K PNGs (`900.6 MiB`) | `3,145.2 ms` | **`223.21 ms`** (`4,035 MB/s`) | **`14.1×` faster** |
| Batch tag 20 × 10 MiB MP4s (`200 MiB`) | `1,051.9 ms` (`200.1 MiB` written) | **`97.36 ms`** (`0.040 MiB` written) | **`10.8×`** · **`5,017×` less SSD wear** |
| Reverse-geocode 200 world coords | `116.4 ms/q` · 1,000/hr cap | **`0.30 µs/q`** (70,308 cities offline) | **`~382,000×` faster** |

Every written format (JPEG, DNG, PNG, MP4, and GeoSetter 10.96 round-trips) passes `ExifTool 13.72 -validate` with **`0` errors, `0` warnings, `0` minor warnings**.

## Comparison

Based on an audit of 29 sites and 93 photographer threads ([docs/competitive-audit.md](../competitive-audit.md)):

| Tool | Common Pain Points | GeoRustSetter |
| :--- | :--- | :--- |
| **GeoSetter 3.5.3** | Unmaintained since 2019, 32-bit OOM crashes, broken IE map, 1,000/hr GeoNames cap, 2,500-pt GPX cap | 64-bit native Rust, 4 zero-API-key basemaps, 70,308-city offline geocoder, 50,000+ GPX points, `ForeignKeys` compatible |
| **ExifTool CLI / GUI** | Perl startup overhead & Defender stalls, `_original` clutter, manual DLL setup for maps | Pure multi-threaded Rust hot path, atomic writes without `_original`, built-in map + CLI |
| **digiKam** | 30–45 min startup scans, multi-GB SQLite catalog bloat, `file.raw.xmp` naming clashes | Direct folder workflow with zero import, `4.11 ms` warm reopen, Adobe-standard `<stem>.xmp` |
| **Lightroom / Bridge** | Subscription & offline lockouts, single-core metadata saves, map outages, weak MP4 GPS | Free (MIT) & local-only, 12-thread batch writes, preserves `crs:*`, native MP4 & PNG GPS |
| **Photo Mechanic** | `$299–$399` (or annual subscription), no interactive map or GPX track sync | Free (MIT), instant embedded previews, interactive map + GPX/KML/FIT/NMEA sync |
| **HoudahGeo** | macOS-only (`~$39`) | Native 64-bit Windows 10/11 build |
| **Exif Pilot / ExifCleaner** | `€79.95` batch plug-in or strip-only Electron wrapper | Full GUI + batch CLI + selective privacy location scrub with `Ctrl+Z` undo |

## Installation & Usage

### Prebuilt Windows x64 Packages

Download from **[GitHub Releases](https://github.com/klanva/GeoRustSetter/releases/latest)** (with `SHA256SUMS.txt`):

* **`GeoRustSetter_0.1.0_x64-setup.exe`** — Windows installer with RU/EN wizard, Start Menu shortcut, CLI, and offline GeoNames database.
* **`GeoRustSetter-0.1.0-windows-x64-portable.zip`** — Portable desktop archive, zero install required.
* **`georustsetter-cli-0.1.0-windows-x64.exe`** — Standalone CLI and benchmark runner.

*(ExifTool is not required — it is only optional if you switch RAW writing from `.xmp` sidecars to direct embedded RAW rewrites.)*

### CLI Examples

```powershell
# Scan a folder into an optional warm-reopen SQLite index
georustsetter scan "D:\Photos\Alps_2026" --recursive --db catalog.db

# Batch tag GPS, heading, location, and keywords
georustsetter tag "D:\Photos\Alps_2026" --recursive `
  --lat 46.5197 --lon 6.6323 --alt 495 --heading 135 `
  --city "Lausanne" --country "Switzerland" --country-code CH --keywords "alps,trip"

# Sync with GPX/KML/FIT/NMEA tracks and offline reverse geocoding
georustsetter sync-gpx "D:\Photos\Alps_2026" --tracks hike.gpx --clock-offset -12 --write
georustsetter geocode "D:\Photos\Alps_2026" --geonames data\geonames --write

# Sync RAW <-> JPEG buddy pairs and export routes
georustsetter sync-buddy "D:\Photos\Alps_2026" "D:\Photos\Alps_2026" --direction both
georustsetter export "D:\Photos\Alps_2026" --format kml --out trip.kml
```

### Build from Source

Requires stable Rust (`x86_64-pc-windows-msvc`) and Visual Studio Build Tools with C++ and Windows SDK:

```powershell
cargo build --release -p grs-desktop -p grs-cli
.\target\release\grs-desktop.exe
```

## License

Released under the [MIT License](../../LICENSE) · Copyright © 2026 klanva.
