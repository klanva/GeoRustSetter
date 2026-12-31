> **Language / Язык:** [Русский](CHANGELOG.md) · **English** &nbsp;|&nbsp; [README](README.en.md) · [Benchmarks](BENCHMARKS.en.md)

# Changelog

## 0.1.0

*2026-12-31 — First Public Release*

**Tag 10,000 RAWs, JPEGs, PNGs, and MP4s on a live 120 FPS map in milliseconds — without re-encoding a pixel, importing a catalog, or paying a monthly subscription.**

### What It Felt Like Before

If you shoot on Windows and care about GPS metadata, you've been stuck choosing between bad options. Classic GeoSetter hasn't been updated since 2019 — its 32-bit process crashes on big folders, its Internet Explorer map breaks, and GeoNames throws hourly quota errors halfway through a trip. Command-line ExifTool scripts wake up Windows Defender and leave `_original` copies doubling your hard drive. Heavy DAMs ask you to sit through 30–45 minute startup scans or lock you behind subscriptions and offline license checks just to drop a few pins on a map.

GeoRustSetter `0.1.0` starts fresh from first principles: a 64-bit native desktop workbench and CLI built to feel instantaneous on real 24–50 MP camera archives.

---

### 🔥 What Changes From Day One

**⚡ Open Giant Folders Instantly — Zero Catalog Import**
* **Before:** Waiting `1.5–4.7 seconds` for ExifTool to read a single shoot (or `30–45 minutes` for a DAM library scan), then waiting all over again every time you reopen the folder.
* **After:** **220 heavy 24–50 MP JPEGs & 28 MB DNGs (`4.53 GiB`) scan in `9.22 ms`** (`166.5×` faster). **1,000 recursive Cyrillic photos scan in `37.76 ms`** (`125.6×` faster) and reopen from the local delta index in **`4.11 ms`** (`1,154×` faster). Even a 10,000-photo folder reloads in **`16.40 ms`**.

**💾 Save Thousands of Photos Without Burning Through Your SSD**
* **Before:** Moving a GPS pin meant rewriting gigabytes of untouched pixel data — `2,829 MiB` written to tag 100 DNGs in `7.9 seconds`, `1,248 MiB` written for 100 JPEGs in `5.3 seconds`, and `200 MiB` rewritten just to geotag 20 MP4 clips.
* **After:**
  * **100 × 28 MB DNG RAWs** tag via standard `.xmp` sidecars in **`62.84 ms`** writing only **`0.123 MiB`** — **`125.7×` faster and `23,049×` less SSD write wear** (with zero RAW bytes touched; optional embedded RAW writing via a warm ExifTool pool is one toggle away).
  * **100 × 24 MP JPEGs** write full GPS, heading, IPTC/XMP address, keywords, and GeoSetter keys in **`434.9 ms`** using only **`1.32 MiB`** of disk writes (`12.2×` faster and **`946×` less SSD wear**), or **`593.5 ms`** with full segment splicing when padding expands — keeping pixels 100% byte-identical either way.
  * **50 × 4K PNGs (`900.6 MiB`)** write lossless `eXIf` + `XMP` chunks in **`223.21 ms`** (`14.1×` faster), and **20 × 10 MiB MP4 clips** write ISO 6709 + QuickTime + XMP GPS in **`97.36 ms`** touching only **`0.040 MiB`** (**`5,017×` less SSD wear**).

**🌍 100% Offline Cities & Elevation — Zero API Keys, Zero Hourly Quotas**
* **Before:** Hitting *"hourly limit of 1000 credits for geosetter has been exceeded"* mid-trip, or waiting `~116 ms` per photo (and ~200 seconds for 200 shots under public rate limits) for online reverse geocoders.
* **After:** **70,308 worldwide cities** resolve straight from memory in **`0.30 µs` per photo** (`0.061 ms` for 200 global coordinates — **`~382,000×` faster per lookup**), paired with **`0.059 µs`** offline SRTM3 elevation. Works identically on an airplane or in the mountains.

**🗺️ A Smooth Modern Map Without Legacy Caps**
* **Before:** Broken Internet Explorer script dialogs, dark Google API watermark tiles, or a hardcoded `2,500`-point cap on GPS tracks.
* **After:** Native map with **4 guaranteed zero-API-key basemaps** (*Satellite*, *OSM*, *Dark OSM*, *Topo*), **All Pins** visible at once with a one-click **Clustered** toggle, interactive **camera FOV azimuth cones**, and **50,000-point GPX tracks** parsed in **`7.89 ms`**, synced to 1,000 photos in **`0.55 ms`**, and clustered in **`0.66 ms`**.

---

### 📈 Measured Results: Before → After

*(Measured on Intel Core i5-12450H 8C/12T, 31.7 GiB RAM, YMTC PC300 NVMe, Windows 11 x64 across a 6.26 GiB / 1,295-file corpus — full details in [BENCHMARKS.en.md](BENCHMARKS.en.md).)*

| Photographer Scenario | Before (Legacy / Baseline) | After (`0.1.0`) | Win |
| :--- | :--- | :--- | :--- |
| Scan 220 heavy photos (`4.53 GiB`) | `1,535.2 ms` *(GeoSetter 10.96)* | **`9.22 ms`** | **`166.5×` faster** |
| Scan 1,000 recursive Cyrillic photos | `4,741.5 ms` *(GeoSetter 10.96)* | **`37.76 ms`** | **`125.6×` faster** |
| Reopen 1,000-photo folder | `4,741.5 ms` *(full rescan)* | **`4.11 ms`** | **`1,154×` faster** |
| Generate 220 heavy grid thumbnails | `45,510.8 ms` *(1T full decode)* | **`1,222.0 ms`** cold · **`6.52 ms`** disk | **`37.2×`** / **`6,980×`** |
| Rapid 1920px preview scrub (100 heavy) | `226.3 ms` p50 *(cold)* | **`0.62 ms`** disk (`1,550 FPS`) · **`0.018 ms`** RAM | **Sub-ms scrub** |
| Tag 100 × 24 MP JPEGs (`1.22 GiB`) | `5,286.2 ms` batch *(`44.5 s` per-file proj.)* | **`434.9 ms`** (`1.32 MiB`) / **`593.5 ms`** | **`12.2×`** · **`946×` less SSD wear** |
| Tag 100 × 28 MB DNG RAWs (`2.76 GiB`) | `7,900.4 ms` *(`2,829 MiB` written)* | **`62.84 ms`** *(`0.123 MiB` written)* | **`125.7×`** · **`23,049×` less SSD wear** |
| Tag 50 × 4K PNGs (`900.6 MiB`) | `3,145.2 ms` *(GeoSetter 10.96)* | **`223.21 ms`** (`4,035 MB/s`) | **`14.1×` faster** |
| Tag 20 × 10 MiB MP4 clips (`200 MiB`) | `1,051.9 ms` *(`200.1 MiB` written)* | **`97.36 ms`** *(`0.040 MiB` written)* | **`10.8×`** · **`5,017×` less SSD wear** |
| Reverse-geocode 200 world coords | `116.4 ms/q` *(Nominatim)* · 1,000/hr cap | **`0.30 µs/q`** *(70,308 cities offline)* | **`~382,000×` per query** |
| Sync 200 RAW ↔ JPEG buddy pairs | Manual / serial scripting | **`1,125.7 ms`** (`177.7 pairs/s`) | **Zero errors** |

---

### ✨ Everyday Photography Workflow

* **Native Windows app.** The Rust interface uses `eframe`, `egui` and `walkers`. Switch between Russian and English from the toolbar.
* **Drop Folders Straight Onto the `.exe`:** Drag any photo folder directly onto the Windows executable in Explorer to launch straight into that shoot with pins and metadata ready.
* **Unified JPEG + PNG + MP4/MOV + RAW Support:** Open an entire folder, pick specific mixed media with **Select Files**, or drag folders, files, and `.gpx / .kml / .kmz / .fit / .nmea` tracks straight onto the window. MP4 and MOV clips open in the system video player.
* **Effortless Geotagging Interactions:** Drag selected photos directly from the grid onto the map; hover between grid and map with instant bi-directional glow; paste Google Maps URLs, DMS coordinates, or decimal pairs with **Smart Coordinate Paste**.
* **Full Tag Inspector & One-Click Privacy:** View every EXIF, IPTC, and XMP tag grouped cleanly with live highlighting on unsaved changes. Share photos without leaking your home address using one-click **Copy GPS**, **Clear GPS**, or **Privacy Scrub All Location** (removes GPS, altitude, heading, and city/sublocation tags while preserving camera and lens metadata).
* **Calibrated Color-Neutral Darkroom Themes:** Choose between WCAG AA verified **Darkroom Neutral** (zero purple cast for honest color judgement), **Daylight Studio**, **OLED Obsidian**, or import your own **Custom JSON Theme**.
* **Tracks and batch editing.** Sync GPX/KML/FIT/NMEA tracks with camera clock correction, copy tags between RAW and JPEG, search within 50 km and export GPX, KML or CSV.

---

### 🛡️ Originals & Compatibility Guaranteed

* **Zero Pixel Re-Encoding:** JPEG image data, PNG pixel blocks, and MP4 video streams remain **100% byte-for-byte identical**.
* **MakerNotes & Lightroom Safe:** Canon/Nikon vendor tags stay intact and Lightroom `crs:*` develop settings survive every write untouched.
* **Clean Validation Across All 6 Formats:** Every written JPEG, DNG, PNG, MP4, and GeoSetter 10.96 round-trip passes `ExifTool 13.72 -validate` with **`0` errors, `0` warnings, `0` minor warnings**, including full bidirectional `XMP-geosetter:ForeignKeys` compatibility.
* **Safe Saves Without Clutter:** Atomic writes leave no `_original` spam behind (optional backup toggle available), a visible **Keep Date** toggle preserves OS file modification times for NAS/Syncthing hygiene, and persistent **Undo / Redo** (`Ctrl+Z` / `Ctrl+Y`) lets you roll back any saved batch.

---

### 📦 Getting Started

Download the ready-to-run Windows x64 packages from **[GitHub Releases](https://github.com/klanva/GeoRustSetter/releases/latest)** (`GeoRustSetter_0.1.0_x64-setup.exe` installer, `GeoRustSetter-0.1.0-windows-x64-portable.zip` portable app, `georustsetter-cli-0.1.0-windows-x64.exe` CLI, and `SHA256SUMS.txt`), or build from source following **[README.en.md](README.en.md#quick-start)** (or **[README.md](README.md#быстрый-старт)**). Full measured data is documented in **[BENCHMARKS.en.md](BENCHMARKS.en.md)** ([Русский](BENCHMARKS.md)).
