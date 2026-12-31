# GeoRustSetter — Design Specification

**Date:** 2026-12-31
**Repository:** `github.com/klanva/GeoRustSetter` (Public, MIT License)
**Target Platform:** Windows 11 x64 (`x86_64-pc-windows-msvc`, AVX2, multi-core, NVMe)
**Reference Baseline:** Installed `GeoSetter 3.5.3.2195` (`C:\Program Files (x86)\GeoSetter\GeoSetter.exe`) — used strictly as an external black-box benchmark baseline and metadata-tag compatibility target. Zero decompiled/proprietary code is used; GeoRustSetter is a 100% clean-room open-source Rust + Tauri v2 implementation.

---

## 1. Intent & Why

Photographers handling modern 24–100+ MP JPEGs and proprietary RAW shoots (CR2/CR3/NEF/ARW/RAF/DNG/ORF/RW2) suffer severe bottlenecks in legacy 32-bit geotagging tools:
- 32-bit memory ceiling (OOM crashes on recursive Flat Mode folders >500 files).
- Legacy single-threaded image decoders (2014–2016) and full-file reads instead of header-only seeking.
- Spawning Perl-packed `ExifTool 10.96` (200–500 ms cold startup, serial full-file rewrites + `_original` bloat).
- Embedded `IE 10+ Trident` map control capped at `2,500` track points with severe pan/zoom jank.
- Online-only reverse geocoding (`api.geonames.org` shared quota, rate limits, broken offline).

**Success Criteria:**
1. **CPU & NVMe Saturated Performance:** Every hot path (folder metadata scan, RAW/JPEG thumbnail generation, batch metadata save, GPX track sync, offline reverse geocoding, filtering/spatial search) runs in parallel across all logical cores (12 threads on `i5-12450H`) with SIMD (`AVX2`) and header-only seeking / surgical splicing — verified by reproducible head-to-head benchmarks (`B1`–`B6`) against `GeoSetter 3.5.3` on identical heavy photo sets.
2. **Zero Risk to Proprietary RAWs:** Default write policy uses microsecond `.xmp` sidecars for proprietary RAWs and lossless, MakerNotes-safe segment splicing for JPEG (zero pixel re-encoding), plus an optional persistent `ExifTool 13.x -stay_open` pool for users requesting direct embedded RAW writes.
3. **Pro-Grade Daily UX:** 60–120 FPS virtualized grid + table view, WebGL2 `MapLibre GL JS v5` map (50k+ clustered pins, 50k+ GPX points, camera FOV azimuth cone, drag-to-geotag, offline tiles), full keyboard navigation, and a color-neutral photography theme engine (`Darkroom Neutral`, `Daylight Studio`, `OLED Obsidian` + custom JSON themes).
4. **Human-Grade Docs & Open-Source Polish:** Clean, zero-slop `README.md`, `CHANGELOG.md`, and `BENCHMARKS.md` published to `https://github.com/klanva/GeoRustSetter`.

---

## 2. Goals, Non-Goals & Anti-Goals

### Goals
- Complete daily geotagging workflow parity with GeoSetter: folder/Flat-Mode browsing, instant thumbnails + full-res lightbox preview, interactive map with markers/clusters/tracks/camera heading FOV cone, GPX/KML/FIT/NMEA track sync with interpolation/clock-drift/timezone/outlier filter, offline reverse geocoding & elevation, batch EXIF/IPTC/XMP editing (including `XMP-geosetter:ForeignKeys`), templates/favorites, copy/paste metadata, undo/redo, date shift, buddy RAW↔JPEG sync, GPX/KML/CSV export.
- Reproducible CLI + benchmark suite (`grs-cli`) capable of generating realistic high-MP JPEG + RAW/DNG + 50k-point GPX corpora and running all 6 before/after benchmarks (`B1`–`B6`) cleanly.
- Real measured numbers only: every reported speedup is backed by fresh command output on this machine.

### Non-Goals
- Decompiling, patching, or redistributing any binary or code from `GeoSetter.exe` or `geosetter_setup.exe`.
- Building a full RAW color-grading/demosaicing editor like Lightroom or Darktable (we extract embedded full-res JPEG previews from RAWs in milliseconds rather than slow 16-bit sensor demosaicing).
- Supporting Windows 7/8 or 32-bit x86.

### Anti-Goals (What Would Make This a Failure)
- Corrupting EXIF `MakerNotes` or losing image bytes during JPEG saves.
- Blocking WebView2's `WebResourceRequested` thread with synchronous custom URI schemes or JSON-encoding `Vec<u8>` thumbnail blobs over IPC.
- Reporting synthetic/guessed speedup numbers instead of real measured timings against `GeoSetter 3.5.3` / its bundled pipeline.
- Shipping generic AI-slop purple gradients or emoji icons in the UI or README.

---

## 3. Architecture & Chosen Approach

**Approaches Considered:**
1. **Approach A (Chosen): Unified 64-bit Rust Workspace + Tauri v2 (`WebView2` + `React 19` + `TanStack Virtual` + `MapLibre GL JS v5`) + `grs-cli`.** Best combination of 12-thread AVX2 Rust speed, WebGL2 mapping with clustering/tracks/FOV cones, crisp HiDPI Windows 11 typography, and token-driven theming.
2. **Approach B (Rejected): Pure Native Rust GUI (`egui`/`wgpu` + `walkers`/`galileo`).** Lower idle RAM (~40 MB vs ~80–130 MB), but lacks mature MapLibre-grade mapping (clustering, styles, draggable pins, rotation) and polished photography UI typography.
3. **Approach C (Rejected): Rust CLI + Local Browser Web App (`axum`).** Faster to build without Tauri/WebView2 bindings, but loses native desktop window ergonomics, filesystem drag-and-drop paths, and unified installer experience.

### Workspace Crates & Responsibilities
1. **`grs-core`** — Domain model (`PhotoRecord`, `GeoPoint`, `LocationInfo`, `MetadataPatch`, `WritePolicy`), metadata tag contract (EXIF GPS + IPTC Core + XMP + `XMP-geosetter:ForeignKeys`), camera sensor crop-factor lookup table (open curated camera DB compatible with `Make Model -> crop_factor`), parallel `rayon` header-only metadata reader (`nom-exif` + `kamadak-exif` + `img-parts` XMP/IPTC reader), surgical lossless JPEG writer (APP1/APP13 segment splicer preserving `MakerNotes`, atomic temp+rename, optional in-place XMP packet padding update), pure-Rust `.xmp` sidecar reader/writer, optional persistent `ExifTool -stay_open` worker pool, date shifter, buddy `RAW ↔ JPEG` metadata sync.
2. **`grs-thumb`** — Multi-stage zero-waste preview pipeline:
   - Stage 1 (sub-ms): 64 KB header peek for JPEG EXIF IFD1 thumbnail.
   - Stage 2 (1–5 ms): Fast embedded JPEG extraction from RAW (`CR2/CR3/NEF/ARW/RAF/DNG/ORF/RW2`) via `rawler` + fast TIFF-IFD/ISOBMFF `JpgFromRaw`/`PreviewImage` offset seek — zero demosaicing.
   - Stage 3 (fallback): SIMD JPEG decode (`zune-jpeg` with AVX2) + `fast_image_resize` (`AVX2`, `RGB8`/`U8x3`, Box/Bilinear for fast grid thumbnails, Lanczos3 for preview).
   - Stage 4 (cache): `redb` persistent binary blob store keyed by `(canonical_path_hash, size, mtime_ns, variant)` with lockless concurrent reads.
3. **`grs-geo`** — Offline geo engine:
   - Parsers for `GPX`, `KML`, `FIT`, `NMEA` into flat sorted `Vec<TrackPoint>` segments.
   - $O(\log N)$ binary-search + linear/SLERP interpolation, configurable `max_gap_secs`, track-derived camera heading (`GPSImgDirection`), camera clock drift offset, timezone/DST handling, runaway outlier filter.
   - Offline reverse geocoding via `kiddo::ImmutableKdTree` over 3D ECEF unit vectors built from GeoNames (`cities5000` + `admin1CodesASCII` + `countryInfo`) — `< 1 µs` per lookup, 100% offline.
   - Offline SRTM `.hgt` `mmap` bilinear elevation reader (`< 1 µs`) + batched async online fallback (`Open-Meteo` / `GeoNames`).
   - Spatial viewport/radius query helpers + `GPX`, `KML`, `CSV` (`%.6f`) exporters.
4. **`grs-index`** — Persistent `SQLite` (`rusqlite` bundled, `WAL` mode, `synchronous=NORMAL`, `mmap_size=256MB`) + `R-Tree` virtual table:
   - Instant warm folder reopen (`mtime` + `size` delta check -> only modified/new files re-parsed).
   - Sub-millisecond multi-facet filtering (has/missing GPS, format, rating, text search, nearby radius / map viewport bbox) and multi-column sorting.
   - Saved templates, map favorites (with radius), and persistent undo/redo edit batches.
5. **`grs-cli`** — Production CLI + benchmark runner (`georustsetter` binary):
   - Subcommands: `scan`, `thumbs`, `tag`, `sync-gpx`, `geocode`, `sync-buddy`, `export`, `bench-corpus`, `bench-run`.
   - Generates deterministic heavy test corpora (real 24–60 MP JPEGs with EXIF+IFD1+MakerNotes+IPTC+XMP, multi-IFD DNG/RAW-like files with embedded JPEG preview + 30 MB payload, 50,000-point GPX tracks) and benchmarks `GeoRustSetter` vs installed `GeoSetter 3.5.3` / `ExifTool 10.96` across `B1`–`B6`, outputting structured JSON + Markdown tables.
6. **`grs-desktop` (`Tauri v2`) + `ui/` (`Vite + React 19 + TypeScript + Tailwind CSS v4 + MapLibre GL JS v5 + TanStack Virtual`)**:
   - Async custom URI protocols `thumb://` and `preview://` via `register_asynchronous_uri_scheme_protocol` backed by `tokio`/`rayon` pool + `Cache-Control: public, max-age=31536000, immutable`.
   - Binary/batched progress streaming via `tauri::ipc::Channel`.
   - Keyboard-first `App Shell` (Density 8/10, Minimalism & Swiss Style, `Fira Sans` + `Fira Code` tabular-nums, `Lucide` SVG icons, WCAG AA ≥ 4.5:1 contrast, `prefers-reduced-motion`).
   - Built-in theme engine (`Darkroom Neutral` default, `Daylight Studio`, `OLED Obsidian`, plus custom JSON seed-token themes with live preview & contrast check).

---

## 4. Global Constraints

- **Rust Toolchain:** `stable-x86_64-pc-windows-msvc` (Rust ≥ 1.89.0 for `rawler 0.8`), release profile `opt-level = 3`, `lto = "thin"`, `codegen-units = 1`, `panic = "abort"` (for binaries).
- **Zero Proprietary Copying:** Clean-room code only; no code or assets copied from `C:\Program Files (x86)\GeoSetter`.
- **Metadata Integrity:** Every JPEG write MUST keep pixel scan data byte-identical (`SOS..EOI`), preserve `MakerNotes`, and pass validation by `ExifTool` (zero errors/warnings). Proprietary RAW writes default to `.xmp` sidecar.
- **No Blocking Main Thread:** Never use synchronous `register_uri_scheme_protocol`; never serialize raw image bytes through JSON IPC; all heavy I/O and decoding runs off UI/WebView2 threads.
- **UI Standards (`ui-ux-pro-max`):** No emojis as UI icons (use `lucide-react` SVGs); visible focus rings; keyboard map navigation (`keyboard: true` + zoom controls + coordinate input); contrast ≥ 4.5:1 in every built-in theme; `tabular-nums` for coordinates/timestamps/EXIF metrics.
- **Honest Benchmarks:** Every benchmark number in `BENCHMARKS.md` and `README.md` MUST come directly from fresh runs on this exact machine (`i5-12450H`, 31.7 GB RAM, NVMe) with hardware specs, corpus sizes, and methodology explicitly stated.
