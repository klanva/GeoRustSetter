[Русский](../../CHANGELOG.md) · **English** &nbsp;|&nbsp; [README](README.md) &nbsp;|&nbsp; [Benchmarks](BENCHMARKS.md)

# Changelog

## [0.2.0] — 2026-12-31

Major **GeoRustSetter** update for Windows x64: native Russian city names on every map and offline, instant streaming open for 2,000+ file folders, rock-solid MP4/MOV video geotagging, Windows creation + modified timestamp preservation, a new Studio workspace, and jitter-free layout resizing.

### What's New

* **Russian city labels on the map & offline geocoding:**
  * *Before:* international locations showed Latin-only labels on the map and English names in offline reverse geocoding.
  * *After:* bundled GeoNames dictionary with **36,484 Russian names** (`Шарм-эль-Шейх`, `Южный Синай`, `Египет`, `Париж`, `Мюнхен`, `Вена`, and more), toggleable offline **`RU` label overlay** across all basemaps, and a new clean **`Clean RU` (`Карта RU`)** basemap with zero foreign text.
* **Instant folder open for large shoots (2,000+ files):**
  * *Before:* opening a big folder blocked the window until every file's metadata finished parsing.
  * *After:* 2-phase progressive streaming — skeleton cards with filenames, sizes, and formats appear in **`< 50 ms`** with zero gray screen, while EXIF/GPS metadata and thumbnails stream in background 64-file batches prioritized by the visible viewport.
* **Reliable `MP4` / `MOV` video geotagging, error dialog & activity log:**
  * *Before:* several real-world MP4 containers failed to accept GPS coordinates without a clear explanation.
  * *After:* supports EOF-extending `mdat size32==0`, trailing zero padding, verbatim `mdir` metadata preservation, and automatic `ExifTool` fallback for fragmented videos. Errors and tool stderr flow into a rotating **`logs/georustsetter.log`** (5 MiB cap), paired with a calm per-file Error Report dialog featuring plain explanations, expandable technical details, Copy, and Open Log.
* **Preserves both Windows timestamps (`CreationTime` + `LastWriteTime`):**
  * *Before:* rewriting a file on Windows could reset its creation date, breaking Explorer sorting and backups.
  * *After:* enabled by default, both creation and modification times stay intact across JPEG, PNG, MP4, `.xmp` sidecars, and `ExifTool` writes.
* **Rock-solid layout resizing & zero grid jitter:**
  * *Before:* in `Grid + Map`, the map height snapped back to minimum; the right inspector drifted wider; clicking thumbnails jittered the grid; and `OLED` kept a bright Windows 11 titlebar.
  * *After:* custom ratio-based splitters persisted in settings (map height never snaps back), fixed right-panel auto-expansion and all 8 grid jitter causes, removed double borders, tightened `WCAG AA` contrast (including `Daylight` and disabled `Save` in `OLED`), and applied true dark Windows 11 DWM titlebars in `OLED`.
* **Studio workspace, Preview tab, hover EXIF card & Settings (`Ctrl+,`):**
  * *3rd inspector tab* **Preview** with wheel zoom, pan, Fit / 100%, and video playback launch.
  * *Three workspace presets:* **Grid + Map**, new **Studio** (grid always visible + live Preview + swappable Map & Tags `⇄`), and **Map + Filmstrip**.
  * *Stationary-mouse EXIF hover card* (`450 ms` default delay; dismisses instantly on click, drag, or scroll): 12 fields (`Name`, `Date Taken`, `Aperture`, `Focal Length`, `Shutter Speed`, `ISO`, `Dimensions`, `File Size`, `File Created`, `Megapixels`, `Make`, `Model` + `GPS / City`).
  * *Rating `?` explainer* documenting `XMP:Rating` (0–5 stars) compatibility across Lightroom, Bridge, digiKam, and Windows Explorer, plus a 4-tab **Settings (`Ctrl+,`)** dialog (Workspace, EXIF Tooltip, Cache & Writing, Tools).
* **True Portable Mode & smart cache management:**
  * Auto-detects `portable.flag` (included in the portable ZIP) or a writable `data\` folder next to the `.exe` and keeps catalog, thumbnails, settings, and logs strictly inside `<exe_dir>\data\` — **zero writes to `%APPDATA%` or `%LOCALAPPDATA%`**.
  * Adds a private **memory-only (no disk cache)** mode, live per-component cache size breakdown, Open Data Folder, and **1-click Clear Cache** that preserves Favorites and templates.
* **Startup `ExifTool` & `FFmpeg` pre-flight check + 1-click install:**
  * Non-blocking startup check with a calm dismissible banner and **no-admin 1-click download/install** into the app's data folder with live progress. Installing `FFmpeg` also enables real extracted video frame thumbnails for `MP4`/`MOV`.
* **Accurate, predictable sorting:**
  * Natural case-insensitive filename sorting (`IMG_2` before `IMG_10`), proper Russian `Е` / `Ё` ordering, missing dates/cities/ratings pinned last in both Asc and Desc, crisp `↑` / `↓` arrows, and clickable Table column headers (`File`, `Size`, `Date`, `City`).

### Release Packages `v0.2.0` (Windows x64)

Available on [GitHub Releases](https://github.com/klanva/GeoRustSetter/releases/tag/v0.2.0):

* `GeoRustSetter_0.2.0_x64-setup.exe` — Windows installer with RU/EN wizard, CLI, and Russian offline GeoNames data
* `GeoRustSetter-0.2.0-windows-x64-portable.zip` — Portable desktop archive (includes `portable.flag` and `geonames_ru.tsv`)
* `georustsetter-cli-0.2.0-windows-x64.exe` — Standalone CLI and B1–B6 benchmark suite
* `SHA256SUMS.txt` — SHA-256 verification checksums

---

## 0.1.0 — 2026-12-31

First public release of **GeoRustSetter** for Windows x64 — a pure native Rust desktop geotagger and CLI for lossless batch metadata editing across JPEG, PNG, MP4/MOV, and RAW files.

### Highlights

* **Pure native Rust UI (zero WebView2 / browser engine):** single-row toolbar with Undo/Redo and built-in `RU / EN` switch, collapsible sidebar with search, live library counts, batch tools, SQLite-persisted Favorites, and GPX tracks, native dark Windows 11 titlebar, plus `Darkroom`, `Daylight`, `OLED`, and JSON themes.
* **Interactive map & navigation:** All Pins visible simultaneously with one-click Clustering, 4 zero-API-key basemaps (*Satellite*, *OSM*, *Dark OSM*, *Topo*), pin hover tooltips, camera FOV azimuth cone, drag-photos-to-map, clickable clusters, draggable map/inspector splitter, and full arrow-key keyboard navigation.
* **EXIF / IPTC / XMP inspector:** direct OS clipboard Smart Paste (decimal, DMS, Google Maps / OSM URLs), aligned All Tags view with GPS/unsaved highlighting, dedicated Location/Editorial/Policy editor tab, and one-click GPS or full location privacy scrub.
* **Lossless writes & verified safety:** JPEG pixels, PNG chunks, and MP4 video streams remain byte-identical; camera `MakerNotes`, Lightroom `crs:*` edits, and `XMP-geosetter:ForeignKeys` stay intact; all 6 formats pass `ExifTool 13.72 -validate` with `0 / 0 / 0`. Includes Keep Date (`preserve_mtime`) and persistent `Ctrl+Z` / `Ctrl+Y` Undo/Redo.
* **Offline geocoder & tracks:** built-in 70,308-city offline geocoder (`0.30 µs/query`), local SRTM3 elevation (`0.059 µs`), GPX/KML/KMZ/FIT/NMEA track sync (50,000+ points), parallel RAW ↔ JPEG buddy sync, and GPX/KML/CSV export.

### Measured Before → After

*(Intel Core i5-12450H, 31.7 GiB RAM, NVMe, Windows 11 x64, 6.26 GiB / 1,295-file corpus — full tables in [BENCHMARKS.md](BENCHMARKS.md).)*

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
