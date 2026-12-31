<p align="center">
  <a href="https://github.com/klanva/GeoRustSetter"><strong>Русский</strong></a> &nbsp;·&nbsp; <strong>English</strong>
  &nbsp;&nbsp;|&nbsp;&nbsp;
  <a href="BENCHMARKS.en.md">Benchmarks</a> (<a href="BENCHMARKS.md">RU</a>)
  &nbsp;&nbsp;|&nbsp;&nbsp;
  <a href="CHANGELOG.en.md">Changelog</a> (<a href="CHANGELOG.md">RU</a>)
  &nbsp;&nbsp;|&nbsp;&nbsp;
  <a href="https://github.com/klanva/GeoRustSetter/releases/latest"><strong>Download Windows x64</strong></a>
</p>

<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/hero-dark.svg">
  <source media="(prefers-color-scheme: light)" srcset="docs/assets/hero-light.svg">
  <img alt="GeoRustSetter — Fast 64-bit Photo Geotagger and Lossless Metadata Workbench" src="docs/assets/hero-dark.svg" width="920">
</picture>

<br/>

[Русский](https://github.com/klanva/GeoRustSetter) · **English**

[![Version](https://img.shields.io/badge/version-0.1.0-0EA5E9?style=flat-square)](CHANGELOG.en.md)
[![License: MIT](https://img.shields.io/badge/license-MIT-10B981?style=flat-square)](LICENSE)
[![Platform](https://img.shields.io/badge/Windows-x64-0369A1?style=flat-square)](#quick-start)
[![Engine](https://img.shields.io/badge/Rust-12--Thread%20Native-F59E0B?style=flat-square)](BENCHMARKS.en.md)
[![ExifTool Validate](https://img.shields.io/badge/ExifTool%2013.72%20Validate-0%20%2F%200%20%2F%200-10B981?style=flat-square)](BENCHMARKS.en.md)

<br/>

**Point at a folder of 10,000 RAWs, JPEGs, PNGs, and MP4s. Tag them on an interactive map — without re-encoding a pixel, importing a catalog, or paying a monthly subscription.**

*The modern 64-bit successor to classic GeoSetter: instant folder browsing, lossless MakerNotes-safe writing, `<1 µs` offline reverse geocoding, and zero API key walls.*

<br/>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/screenshot-darkroom.png">
  <source media="(prefers-color-scheme: light)" srcset="docs/assets/screenshot-daylight.png">
  <img alt="GeoRustSetter Desktop — Darkroom Neutral & Daylight Studio Workspace" src="docs/assets/screenshot-darkroom.png" width="920">
</picture>

<br/><br/>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/glance-dark.svg">
  <source media="(prefers-color-scheme: light)" srcset="docs/assets/glance-light.svg">
  <img alt="166x faster scan, 125x faster RAW tagging, 23,049x less SSD write wear, 0.30 us offline geocoding" src="docs/assets/glance-dark.svg" width="920">
</picture>

</div>

<br/>

<table>
<tr>
<td width="33%" valign="top">
  <a href="#why-every-other-geotagger-drives-photographers-crazy"><strong>Every Flaw Flipped</strong></a><br/>
  <sub>93 real complaints across 9 tools — solved one by one</sub>
</td>
<td width="33%" valign="top">
  <a href="#speed-that-hits-hardware-limits"><strong>Measured Hardware Speed</strong></a><br/>
  <sub>6.26 GiB corpus · head-to-head vs GeoSetter &amp; ExifTool</sub>
</td>
<td width="33%" valign="top">
  <a href="#built-for-everyday-photography"><strong>Everyday Photography UX</strong></a><br/>
  <sub>All pins at once, FOV cones, drag-to-map, MP4 support</sub>
</td>
</tr>
<tr>
<td width="33%" valign="top">
  <a href="#all-the-staples-you-expect"><strong>Complete Toolkit</strong></a><br/>
  <sub>GPX/FIT sync, buddy pairs, filters, exports &amp; CLI</sub>
</td>
<td width="33%" valign="top">
  <a href="#safety-first-zero-risk-to-your-originals"><strong>Originals Untouched</strong></a><br/>
  <sub>Byte-identical pixels, MakerNotes &amp; Lightroom edits safe</sub>
</td>
<td width="33%" valign="top">
  <a href="#quick-start"><strong>Quick Start &amp; CLI</strong></a><br/>
  <sub>Desktop app, automation CLI, and local benchmark suite</sub>
</td>
</tr>
</table>

---

## Why Every Other Geotagger Drives Photographers Crazy

Before writing a line of polish, we audited **29 photography sites and 93 real user threads** (Reddit, DPReview, Adobe Community, GeoSetter MantisBT, KDE Bugzilla, Pixls.us, GitHub — full citations in [docs/competitive-audit.md](docs/competitive-audit.md)). Photographers aren't asking for sci-fi features. They're exhausted by the same nine traps:

* **Classic GeoSetter died in October 2019.** Its 32-bit process runs out of memory on large recursive folders, its embedded Internet Explorer map throws script errors and dark Google tiles, updating ExifTool past `12.76` breaks Perl paths, and its shared GeoNames account constantly trips *"hourly limit of 1000 credits exceeded"*.
* **ExifTool CLI & wrappers stall on Windows.** Spawning Perl per file triggers Windows Defender (`MsMpEng.exe`) freezes, default `_original` backups quietly double your disk usage, and GUI wrappers ask you to hunt down `WebView2Loader.dll` just to render a map.
* **Heavy DAMs hijack your afternoon.** Want to tag one weekend folder? `digiKam` can burn **30–45 minutes** on startup scans and bloat SQLite databases past `10–20 GB` (while writing `photo.raw.xmp` files that clash with Lightroom's `photo.xmp`). `Lightroom Classic` locks you into mandatory catalog imports, stalls on a single CPU core during *"Save Metadata to File"*, flashes *"Map is offline"*, and nags your license when you travel without Wi-Fi.
* **Paid alternatives either price you out, lock your OS, or skip the map.** `Photo Mechanic` charges **`$299–$399`** (or `$149–$249/yr`) with 1-year update cutoffs and no interactive map explorer. `HoudahGeo` is **macOS-only**. `Exif Pilot` hides batch editing behind a **`€79.95`** plug-in sold *"as is, no support, no upgrades"*. `ExifCleaner` is a slow Electron app that only strips tags blindly.
* **Sloppy bulk editors quietly wreck files.** Shift a single TIFF byte offset and camera `MakerNotes` corrupt; save a naive XMP block and all your Lightroom `crs:*` develop sliders vanish; tag an MP4 or PNG and half of tools either refuse or drop the GPS coordinates entirely.

Every single one of those pain points became a hard requirement in **GeoRustSetter**:

| Tool | What Drives Photographers Crazy | How GeoRustSetter Flips It |
| :--- | :--- | :--- |
| **GeoSetter 3.5.3** | Unmaintained since 2019 · 32-bit OOM crashes · dead IE map · broken ExifTool updater · 1,000/hr GeoNames cap · 2,500-pt track cap | **64-bit native Rust** · walkers with 4 zero-API-key basemaps · **`0.30 µs` offline geocoder** (70,308 cities) · 50,000+ GPX points · full `ForeignKeys` round-trip |
| **ExifTool CLI / GUI** | Perl cold-start stalls · Windows Defender freezes · `_original` disk doubling · no map in CLI · manual DLL setup | **Zero Perl in the hot path** (12-thread Rust native readers/writers) · atomic saves with no `_original` spam · built-in native map + full tag inspector + native CLI |
| **digiKam** | 30–45 min cold startups · 10–20 GB SQLite bloat · dense UI · `file.ext.xmp` sidecar clashes | **Zero catalog import** · open any folder instantly (`4.11 ms` warm reopen) · clean darkroom UI · Adobe-standard `<stem>.xmp` sidecars |
| **Lightroom / Bridge** | Subscription & offline license lockouts · 1-core 100% CPU saves · *"Map is offline"* outages · dropped Bridge batch writes & broken MP4 GPS | **Free forever (MIT), 100% local & offline** · 12-thread verified batch writes · preserves Lightroom `crs:*` edits untouched · native MP4 & PNG GPS writing |
| **Photo Mechanic** | `$299–$399` (or `$149–$249/yr`) · 1-yr update freeze · no interactive map or GPX track explorer | **`$0` MIT open-source** · embedded IFD1 & RAW preview speeds (`14–51 ms`) · full interactive native map + GPX/KML/FIT/NMEA sync |
| **HoudahGeo** | macOS-only (`~$39`) — completely unavailable on Windows | **Windows 11 x64-first native binary**, free & open-source |
| **Exif Pilot** | `€79.95` batch plug-in paywall · *"as is, no support, no upgrades"* · mostly JPEG-only writes | **Unlimited batch GUI + CLI free** · lossless JPEG, PNG, MP4/MOV, and RAW `.xmp` (plus optional embedded RAW pool) |
| **ExifCleaner** | Bloated slow Electron app · strip-only (can't view, edit, or selectively clear GPS) | **Native Windows application** · inspect, edit, geotag, or **one-click Clear GPS / Scrub All Location** with Undo/Redo |
| **Generic Editors** | Corrupt camera `MakerNotes` · wipe Lightroom `crs:*` edits · ignore PNG/MP4 GPS | **Byte-identical pixels**, MakerNotes-safe TIFF splicing, lossless XMP namespace preservation, **`ExifTool 13.72 -validate = 0 0 0`** across all 6 formats |

---

## Speed That Hits Hardware Limits

Why does tagging a folder of 24 MP JPEGs and 28 MB RAWs usually feel like watching paint dry? Because legacy tools spawn an external Perl interpreter, read entire multi-megabyte image payloads just to grab 40 bytes of EXIF, rewrite 100% of your pixels on every tiny coordinate tweak, and wait on rate-limited HTTP servers to look up a city name.

GeoRustSetter flips the whole pipeline: it stops reading JPEGs the moment pixel data begins, pulls embedded thumbnails and RAW previews without full demosaicing, splices metadata without touching image pixels, writes tiny `.xmp` sidecars for RAWs, and resolves cities straight from an in-memory 3D spatial index.

<div align="center">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/architecture-dark.svg">
  <source media="(prefers-color-scheme: light)" srcset="docs/assets/architecture-light.svg">
  <img alt="Old 32-bit Workflow vs GeoRustSetter 12-Thread Pipeline" src="docs/assets/architecture-dark.svg" width="920">
</picture>
</div>

<br/>

### Measured Before → After

Tested head-to-head on the exact same machine (**Intel Core i5-12450H 8C/12T, 31.7 GiB RAM, YMTC PC300 NVMe, Windows 11 x64, `--release`**) against a **6.26 GiB / 1,295-file** high-entropy corpus across 6 formats (24 MP & 50 MP JPEGs, 28 MB DNG RAWs, 4K PNGs, 1080p MP4s, Cyrillic folders, and 50,000-point GPX tracks). Every number below comes verbatim from [benchmarks/results.json](benchmarks/results.json):

| Real Photographer Scenario | Before (Legacy / Baseline) | After (**GeoRustSetter 12T**) | Gain |
| :--- | :--- | :--- | :--- |
| **Scan 220 heavy photos** (`4.53 GiB`: 24/50 MP JPEG + 28 MB DNG) | `1,535.2 ms` *(GeoSetter ET 10.96)* | **`9.22 ms`** (`23,854 files/s`) | **`166.5×` faster** |
| **Scan 1,000 recursive Cyrillic photos** (`667.7 MiB`, 10 folders) | `4,741.5 ms` *(GeoSetter ET 10.96)* | **`37.76 ms`** (`26,483 files/s`) | **`125.6×` faster** |
| **Reopen 1,000-photo folder** (warm delta check) | `4,741.5 ms` *(full rescan)* | **`4.11 ms`** *(10k photos: `16.40 ms`)* | **`1,154×` faster** |
| **Generate 220 heavy grid thumbnails** (cold / cached) | `45,510.8 ms` *(1T full decode)* | **`1,222.0 ms`** cold · **`6.52 ms`** disk | **`37.2×`** / **`6,980×`** |
| **Rapid 1920px lightbox scrubbing** (100 heavy files) | `226.3 ms` p50 *(cold single-shot)* | **`0.62 ms`** disk (`1,550 FPS`) · **`0.018 ms`** RAM | **Sub-ms scrub** |
| **Batch tag 100 × 24 MP JPEGs** (`1.22 GiB`, full GPS + IPTC + XMP) | `5,286.2 ms` batch *(`44.5 s` per-file proj.)* | **`434.9 ms`** in-place (`1.32 MiB`) · **`593.5 ms`** splice | **`12.2×`** · **`946×` less SSD wear** |
| **Batch tag 100 × 28 MB DNG RAWs** (`2.76 GiB`) | `7,900.4 ms` *(`2,829 MiB` rewritten)* | **`62.84 ms`** `.xmp` *(`0.123 MiB` written)* | **`125.7×`** · **`23,049×` less SSD wear** |
| **Batch tag 50 × 4K PNGs** (`900.6 MiB`, pixels untouched) | `3,145.2 ms` *(GeoSetter ET 10.96)* | **`223.21 ms`** (`4,035 MB/s`, `IDAT` identical) | **`14.1×` faster** |
| **Batch tag 20 × 10 MiB MP4 clips** (`200.0 MiB`, video untouched) | `1,051.9 ms` *(`200.1 MiB` rewritten)* | **`97.36 ms`** *(`0.040 MiB` written)* | **`10.8×`** · **`5,017×` less SSD wear** |
| **Sync 1,000 photos to 50,000-pt GPX tracks** | Hard cap `2,500` pts *(GeoSetter)* | Parse **`7.89 ms`** · Sync **`0.55 ms`** · Cluster **`0.66 ms`** | **20× above cap in `<1 ms`** |
| **Reverse-geocode 200 world coords** (City/State/Country) | `116.4 ms/q` *(live Nominatim)* · 1,000/hr cap | **`0.30 µs/q`** offline *(70,308 cities, 0 API keys)* | **`~382,000×` per query** |
| **Lookup elevation for 200 coords** (SRTM3 `.hgt` tiles) | Online API round-trip | **`0.059 µs/q`** *(0.012 ms total, 100% offline)* | **Instant offline** |

> Full methodology, all B1–B6 tables, Windows Defender notes, and exact reproduction commands live in **[BENCHMARKS.en.md](BENCHMARKS.en.md)** ([Русский](BENCHMARKS.md)).

---

## Built for Everyday Photography

Benchmarks win arguments; daily ergonomics keep a tool pinned to your taskbar. GeoRustSetter is designed around how photographers actually work after a trip or shoot:

* **All geotagged pins at a glance — just like classic GeoSetter.** Every tagged shot appears on the native map simultaneously by default, with a one-click **Clustered** toggle when you open a 50,000-photo archive. Switch seamlessly between **4 guaranteed zero-API-key basemaps** (*Satellite*, *OSM*, *Dark OSM*, *Topo*).
* **Bi-directional live sync + camera FOV cone.** Hover any thumbnail in the grid and its pin pulses on the map; hover a pin on the map and the photo highlights in the grid. When a photo has a compass bearing, an interactive **field-of-view azimuth cone** shows exactly where your lens was pointed.
* **Drag, drop, paste — tagged in two seconds.**
  * **Drag selected photos straight from the grid onto the map** to drop a batch onto an exact building or ridge.
  * **Smart Coordinate Paste:** Copy a raw Google Maps URL (`https://www.google.com/maps/@48.8584,2.2945,17z`), DMS string (`48°51'30.2"N 2°17'40.2"E`), or decimal pair and paste it directly into the map bar or inspector.
  * **Drop anything onto the window — or straight onto the `.exe`:** Open a full folder, use **Select Files** for mixed **JPEG, PNG, MP4/MOV, and RAW** shots, drag `.gpx / .kml / .kmz / .fit / .nmea` track files straight onto the app, or drop any photo folder directly onto `GeoRustSetter.exe` in Windows Explorer to launch straight into it.
* **Photo and video preview.** Press `Space` or double-click to preview a photo. MP4 and MOV clips open in the system video player. Edit their coordinates on the map or in the inspector.
* **Full EXIF / IPTC / XMP inspector + surgical privacy controls.** Click any file to inspect every raw metadata tag grouped cleanly by section, with **live amber highlighting** on unsaved edits. Need to share a shot safely? Hit one-click **Copy GPS**, **Clear GPS**, or **Privacy Scrub All Location** (wipes coordinates, altitude, heading, *and* city/sublocation tags while leaving your camera, lens, and exposure EXIF untouched).
* **Instant `RU / EN` language switch + color-neutral darkroom themes (WCAG AA verified).** Toggle the entire interface between **English** and **Russian** in one toolbar click without restarting. Ships with calibrated **Darkroom Neutral** (zero purple color cast while judging photos), **Daylight Studio**, and **OLED Obsidian**, plus a **Custom JSON Theme Engine** so you can tune every surface and accent to your monitor.

---

## All the Staples You Expect

*(Yes, we didn't forget the workflow workhorses you rely on every weekend.)*

| Track & Time Sync | Tagging & Organization | Interop & Export | Power & Automation |
| :--- | :--- | :--- | :--- |
| GPX 1.1 / KML / KMZ / FIT / NMEA | RAW ↔ JPEG buddy pair sync | GeoSetter `ForeignKeys` round-trip | Production `georustsetter` CLI |
| Camera clock drift compensation | Copy and paste metadata | Export to GPX, KML, and CSV | Flat Mode recursive subfolders |
| Capture time adjustment | Search by filename, city or camera | Adobe `<stem>.xmp` sidecars | Multi-facet + 50 km nearby filter |
| Heading derivation from tracks | Ratings, captions, keywords | Optional embedded RAW ExifTool pool | Full Unicode & Cyrillic paths |
| CLI elevation via SRTM3 `.hgt` elevation | Live batch dirty-state counter | `JPEG · PNG · MP4/MOV · 10 RAWs` | Live status bar |

---

## Safety First: Zero Risk to Your Originals

You shouldn't have to cross your fingers before clicking **Save** on irreplaceable shoots.

* **Zero pixel re-encoding.** JPEG image data (`SOS..EOI`), PNG pixel chunks (`IDAT`), and MP4 video streams (`mdat`) remain **100% byte-for-byte identical** — verified programmatically on every benchmark run.
* **`MakerNotes` & Lightroom edits stay intact.** Little-Endian Canon and Big-Endian Nikon `MakerNotes` offsets stay untouched, and existing Lightroom `crs:*` develop settings, ratings, and hierarchical keywords survive every write.
* **Verified `0 / 0 / 0` across all 6 formats.** Every written JPEG, DNG, PNG, MP4, and GeoSetter 10.96 round-trip passes `ExifTool 13.72 -validate` with **`0` errors, `0` warnings, `0` minor warnings**.
* **Atomic writes, zero `_original` bloat, reversible.** Files save via temp-file + atomic rename (with optional `_original` backup if you want it), include a visible **Keep Date (`preserve_mtime`)** toggle in the inspector so NAS/Syncthing backups don't re-upload unchanged archives, and log every batch into persistent **Undo / Redo** (`Ctrl+Z` / `Ctrl+Y`).

---

## Quick Start

### Option A — Download Prebuilt Windows x64 Packages *(Recommended, No Build Required)*

Grab the latest release directly from **[GitHub Releases](https://github.com/klanva/GeoRustSetter/releases/latest)** (with `SHA256SUMS.txt` verification):

* **`GeoRustSetter_0.1.0_x64-setup.exe`** — Standard Windows installer with Start Menu shortcut & uninstaller
* **`GeoRustSetter-0.1.0-windows-x64-portable.zip`** — Portable Desktop app (unzip & run anywhere with zero install; drag any photo folder onto the `.exe` in Explorer; switch `RU / EN` anytime from the toolbar)
* **`georustsetter-cli-0.1.0-windows-x64.exe`** — Standalone Automation CLI & local B1–B6 benchmark suite

For Windows 10 and 11 x64. The desktop app uses Rust, `eframe`, `egui` and `walkers`. The installer and ZIP include `GeoRustSetter.exe`, `georustsetter-cli.exe` and GeoNames data for offline city lookup. New map tiles require a network connection. ExifTool is optional for embedded RAW writes.

### Option B — Build from Source

Install stable Rust for `x86_64-pc-windows-msvc` and Visual Studio Build Tools with the C++ toolchain and Windows SDK.

#### 1. Build & Launch the Desktop App

```powershell
# Build the native desktop app and CLI
cargo build --release -p grs-desktop -p grs-cli
.\target\release\grs-desktop.exe
```

#### 2. Build & Run the Automation CLI

```powershell
cargo build --release -p grs-cli
```

```powershell
# Fast recursive header-only scan (with optional SQLite warm-reopen index)
.\target\release\georustsetter.exe scan "D:\Photos\Alps_2026" --recursive --db catalog.db

# Batch tag GPS, heading, location, and keywords (lossless JPEG splice + .xmp for RAWs)
.\target\release\georustsetter.exe tag "D:\Photos\Alps_2026" --recursive `
  --lat 46.5197 --lon 6.6323 --alt 495 --heading 135 `
  --city "Lausanne" --country "Switzerland" --country-code CH --keywords "alps,trip"

# Synchronize a folder against GPX/KML/FIT/NMEA tracks (with clock drift offset)
.\target\release\georustsetter.exe sync-gpx "D:\Photos\Alps_2026" --tracks hike.gpx --clock-offset -12 --write

# 100% offline reverse geocoding (+ optional SRTM3 .hgt elevation tiles)
.\target\release\georustsetter.exe geocode "D:\Photos\Alps_2026" --geonames data\geonames --write

# Sync GPS & metadata across RAW <-> JPEG buddy pairs and export to GPX / KML / CSV
.\target\release\georustsetter.exe sync-buddy "D:\Photos\Alps_2026" "D:\Photos\Alps_2026" --direction both
.\target\release\georustsetter.exe export "D:\Photos\Alps_2026" --format kml --out trip.kml
```

#### 3. Reproduce the Benchmarks Locally

```powershell
.\target\release\georustsetter.exe bench-corpus --out benchmarks\corpus --force
.\target\release\georustsetter.exe bench-run --corpus benchmarks\corpus --out benchmarks\results.json
```

---

## Documentation

| Document | What's Inside |
| :--- | :--- |
| **[BENCHMARKS.en.md](BENCHMARKS.en.md)** · ([Русский](BENCHMARKS.md)) | Full B1–B6 benchmark tables, hardware spec, corpus breakdown, Defender notes & reproduction steps |
| **[CHANGELOG.en.md](CHANGELOG.en.md)** · ([Русский](CHANGELOG.md)) | Human-readable release notes written around real photographer wins |
| **[docs/competitive-audit.md](docs/competitive-audit.md)** | 29-site / 93-source competitive audit behind every design decision |
| **[README.md](https://github.com/klanva/GeoRustSetter)** | Полная версия этой страницы на русском языке (по умолчанию) |

---

<div align="center">
  <sub>Released under the <a href="LICENSE">MIT License</a> · Copyright © 2026 klanva</sub>
</div>
