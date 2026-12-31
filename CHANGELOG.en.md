[Русский](CHANGELOG.md) · **English** &nbsp;|&nbsp; [README](README.en.md) &nbsp;|&nbsp; [Benchmarks](BENCHMARKS.en.md)

# Changelog

## 0.1.0 — 2026-12-31

First public release of **GeoRustSetter** for Windows x64 — a pure native Rust desktop geotagger and CLI for lossless batch metadata editing across JPEG, PNG, MP4/MOV, and RAW files.

### Highlights

* **Pure native Rust UI (zero WebView2 / browser engine):** single-row toolbar with Undo/Redo and built-in `RU / EN` switch, collapsible sidebar with search, live library counts, batch tools, SQLite-persisted Favorites, and GPX tracks, native dark Windows 11 titlebar, plus `Darkroom`, `Daylight`, `OLED`, and JSON themes.
* **Interactive map & navigation:** All Pins visible simultaneously with one-click Clustering, 4 zero-API-key basemaps (*Satellite*, *OSM*, *Dark OSM*, *Topo*), pin hover tooltips, camera FOV azimuth cone, drag-photos-to-map, clickable clusters, draggable map/inspector splitter, and full arrow-key keyboard navigation.
* **EXIF / IPTC / XMP inspector:** direct OS clipboard Smart Paste (decimal, DMS, Google Maps / OSM URLs), aligned All Tags view with GPS/unsaved highlighting, dedicated Location/Editorial/Policy editor tab, and one-click GPS or full location privacy scrub.
* **Lossless writes & verified safety:** JPEG pixels, PNG chunks, and MP4 video streams remain byte-identical; camera `MakerNotes`, Lightroom `crs:*` edits, and `XMP-geosetter:ForeignKeys` stay intact; all 6 formats pass `ExifTool 13.72 -validate` with `0 / 0 / 0`. Includes Keep Date (`preserve_mtime`) and persistent `Ctrl+Z` / `Ctrl+Y` Undo/Redo.
* **Offline geocoder & tracks:** built-in 70,308-city offline geocoder (`0.30 µs/query`), local SRTM3 elevation (`0.059 µs`), GPX/KML/KMZ/FIT/NMEA track sync (50,000+ points), parallel RAW ↔ JPEG buddy sync, and GPX/KML/CSV export.

### Measured Before → After

*(Intel Core i5-12450H, 31.7 GiB RAM, NVMe, Windows 11 x64, 6.26 GiB / 1,295-file corpus — full tables in [BENCHMARKS.en.md](BENCHMARKS.en.md).)*

| Scenario | Before (GeoSetter 10.96 / 1T / Online) | After (`0.1.0`) | Gain |
| :--- | :--- | :--- | :--- |
| Scan 220 heavy photos (`4.53 GiB`) | `1,535.2 ms` | **`9.22 ms`** | **`166.5×` faster** |
| Scan 1,000 recursive Cyrillic photos | `4,741.5 ms` | **`37.76 ms`** (reopen **`4.11 ms`**) | **`125.6×`** / **`1,154×`** |
| Generate 220 heavy thumbnails | `45,510.8 ms` (1 thread) | **`1,222.0 ms`** cold / **`6.52 ms`** cached | **`37.2×`** / **`6,980×`** |
| Batch tag 100 × 24 MP JPEGs | `5,286.2 ms` (`1,248 MiB` written) | **`434.9 ms`** (`1.32 MiB` in-place) | **`12.2×`** · **`946×` less SSD wear** |
| Batch tag 100 × 28 MiB DNG RAWs | `7,900.4 ms` (`2,829 MiB` written) | **`62.84 ms`** (`0.123 MiB` `.xmp`) | **`125.7×`** · **`23,049×` less SSD wear** |
| Batch tag 50 × 4K PNGs | `3,145.2 ms` | **`223.21 ms`** (`IDAT` identical) | **`14.1×` faster** |
| Batch tag 20 × 10 MiB MP4 clips | `1,051.9 ms` (`200.1 MiB` written) | **`97.36 ms`** (`0.040 MiB`, `mdat` identical) | **`10.8×`** · **`5,017×` less SSD wear** |
| Reverse-geocode 200 world coords | `116.4 ms/q` · 1,000/hr cap | **`0.30 µs/q`** (70,308 cities offline) | **`~382,000×` faster** |

### Release Packages (Windows x64)

Available on [GitHub Releases](https://github.com/klanva/GeoRustSetter/releases/tag/v0.1.0):

* `GeoRustSetter_0.1.0_x64-setup.exe` — Windows installer with RU/EN wizard, CLI, and offline GeoNames database
* `GeoRustSetter-0.1.0-windows-x64-portable.zip` — Portable desktop archive, zero install
* `georustsetter-cli-0.1.0-windows-x64.exe` — Standalone CLI and B1–B6 benchmark suite
* `SHA256SUMS.txt` — SHA-256 verification checksums
