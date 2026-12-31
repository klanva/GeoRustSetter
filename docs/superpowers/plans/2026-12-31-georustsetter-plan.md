# GeoRustSetter Implementation Plan

> **For agentic workers:** Executed via `/swarm` parallel crate/module workers with strict file ownership boundaries and independent verification. Check off steps as completed.

**Goal:** Build `GeoRustSetter` — a 64-bit clean-room Rust + Tauri v2 desktop photo geotagger & metadata workbench + CLI benchmark suite that saturates multi-core AVX2 CPU and NVMe I/O on heavy photo libraries and proves massive before/after speedups against installed `GeoSetter 3.5.3`.

**Architecture:** Modular Cargo workspace (`grs-core`, `grs-thumb`, `grs-geo`, `grs-index`, `grs-cli`, `grs-desktop`) plus a `Vite + React 19 + TypeScript + Tailwind CSS v4 + TanStack Virtual + MapLibre GL JS v5` desktop UI. All hot paths run in Rust across all logical threads (`rayon`) with header-only seeking (`nom-exif`), MakerNotes-safe lossless JPEG segment splicing (`img-parts`), microsecond `.xmp` sidecars for proprietary RAWs (plus optional persistent `ExifTool 13.x -stay_open` pool), embedded RAW preview extraction (`rawler` + `zune-jpeg` + `fast_image_resize` AVX2 RGB8), `redb` thumbnail blob cache, `SQLite WAL + R-Tree` catalog index, and `<1 µs` offline GeoNames `kiddo` KD-tree reverse geocoding.

**Tech Stack:** Rust (`stable-x86_64-pc-windows-msvc`, 2024/2021 edition), `rayon`, `nom-exif`, `kamadak-exif`, `img-parts`, `quick-xml`, `rawler`, `zune-jpeg`, `fast_image_resize`, `redb`, `rusqlite` (bundled + rtree), `gpx`, `kml`, `fitparser`, `kiddo`, `tauri` v2, `React` 19, `TypeScript`, `Tailwind CSS` v4, `@tanstack/react-virtual`, `maplibre-gl` v5, `lucide-react`, `zustand`.

**Spec:** [2026-12-31-georustsetter-design.md](../specs/2026-12-31-georustsetter-design.md)

## Global Constraints

- Target: `stable-x86_64-pc-windows-msvc`; release profile `opt-level = 3`, `lto = "thin"`, `codegen-units = 1`.
- Zero proprietary code/assets from `C:\Program Files (x86)\GeoSetter`.
- JPEG saves MUST keep compressed image scan data (`SOS..EOI`) byte-identical, preserve `MakerNotes`, and pass `exiftool` validation with 0 errors.
- Proprietary RAW writes default to `.xmp` sidecar; embedded RAW writes use persistent `ExifTool -stay_open` pool.
- Desktop thumbnail delivery MUST use `register_asynchronous_uri_scheme_protocol` (never sync, never JSON-encoded bytes).
- UI MUST follow `ui-ux-pro-max` rules: `lucide-react` SVGs (no emojis), WCAG AA ≥ 4.5:1 contrast across all 3 built-in themes (`Darkroom Neutral`, `Daylight Studio`, `OLED Obsidian`) + custom JSON themes, `Fira Sans` + `Fira Code` (`tabular-nums`), visible focus rings, `MapLibre keyboard: true`, `prefers-reduced-motion`.
- Benchmarks MUST report strictly measured numbers from this machine (`i5-12450H`, 12 logical processors, 31.7 GB RAM, NVMe) with zero fabricated baselines.

## Review Focus

1. **Corrupted/truncated/zero-byte image files & non-standard EXIF headers:** Scanner and thumbnail pipeline must skip gracefully with a structured per-file error without panicking or stalling the parallel rayon pool.
2. **Unicode / Cyrillic / spaces / long Windows paths (`\\?\`):** File paths, XMP sidecar pairing, SQLite keys, `thumb://` URL encoding, and `ExifTool -@ -` stdin args must handle Cyrillic folder names and spaces cleanly.
3. **Southern/Western hemisphere & negative-altitude coordinates (e.g., `-33.8688, -151.2093, -42.5m`):** Must write unsigned DMS/rational values paired with exact `S`/`W` and `GPSAltitudeRef = 1`, never negative unsigned rationals or flipped signs.
4. **JPEG `MakerNotes` offset integrity & atomic save safety:** Writing GPS + IPTC + XMP to a JPEG with a complex `MakerNotes` block must preserve `MakerNotes` intact and write via same-directory temp file + atomic replace so power loss never corrupts the original.
5. **High-speed scrolling & rapid folder switching in UI:** Switching folders mid-scan or scrolling 10,000+ items rapidly must cancel stale thumbnail/scan jobs cleanly without memory leaks, stale UI rows, or WebView2 stalls.

---

### Task 1: Workspace Scaffold & Shared Types (`grs-core` foundation)
- **Owner:** Coordinator (initial clean workspace skeleton so all swarm workers compile against locked interfaces).
- **Files:** Root `Cargo.toml`, `.gitignore`, `LICENSE`, `crates/grs-core/Cargo.toml`, `crates/grs-core/src/lib.rs`, `crates/grs-core/src/model.rs`, plus crate stubs for `grs-thumb`, `grs-geo`, `grs-index`, `grs-cli`, `grs-desktop`.
- **Verification:** `cargo check --workspace` passes with 0 errors.

### Task 2: Zero-Copy Metadata Scanner, Surgical JPEG Writer, XMP Sidecars & ExifTool Pool (`grs-core`)
- **Owner:** Swarm worker `core-meta`.
- **Files:** `crates/grs-core/src/{scanner.rs, jpeg_writer.rs, xmp.rs, iptc.rs, exiftool_pool.rs, cameras.rs, buddy.rs, error.rs}` + comprehensive unit & round-trip integration tests.
- **Interfaces:**
  - `scan_directory(root: &Path, recursive: bool, on_progress: impl Fn(ScanProgress) + Sync) -> Result<Vec<PhotoRecord>>`
  - `read_photo_metadata(path: &Path) -> Result<PhotoRecord>`
  - `apply_metadata_batch(patches: &[MetadataWriteJob], policy: &WritePolicy, exiftool: Option<&ExifToolPool>) -> BatchWriteReport`
  - `sync_buddy_files(left: &Path, right: &Path, opts: &BuddySyncOptions) -> Result<BuddySyncReport>`
  - `lookup_crop_factor(make: &str, model: &str) -> Option<f32>`
- **Review Focus Tests:** Unicode/Cyrillic paths, corrupted/0-byte files, S/W hemisphere + negative altitude round-trip, JPEG `SOS..EOI` byte-identity + `MakerNotes` preservation + `exiftool` external validation.

### Task 3: Blazing 12-Thread Thumbnail, RAW Preview & `redb` Cache Engine (`grs-thumb`)
- **Owner:** Swarm worker `thumb-engine`.
- **Files:** `crates/grs-thumb/Cargo.toml`, `crates/grs-thumb/src/{lib.rs, extract.rs, decode.rs, cache.rs, pipeline.rs}`.
- **Interfaces:**
  - `ThumbCache::open(path: &Path) -> Result<Self>`
  - `ThumbEngine::get_or_generate(&self, path: &Path, variant: ThumbVariant) -> Result<Bytes>`
  - `ThumbEngine::prewarm_batch(&self, paths: &[PathBuf], variant: ThumbVariant, cancel: &AtomicBool, on_done: impl Fn(usize, usize) + Sync) -> PrewarmStats`
- **Mechanics:** 64 KB IFD1 EXIF thumb peek -> RAW `PreviewImage`/`JpgFromRaw` offset seek (`rawler` + fast TIFF/ISOBMFF scanner) -> `zune-jpeg` SIMD decode -> `fast_image_resize` AVX2 `RGB8` (`U8x3`) downscale -> JPEG/WebP encode -> `redb` cache keyed by `(hash(path), size, mtime_ns, variant)`.

### Task 4: Offline Geo Engine — Tracks, KD-Tree Reverse Geocoder, SRTM & Exports (`grs-geo`)
- **Owner:** Swarm worker `geo-engine`.
- **Files:** `crates/grs-geo/Cargo.toml`, `crates/grs-geo/src/{lib.rs, tracks.rs, sync.rs, geocoder.rs, elevation.rs, cluster.rs, export.rs}` + compact offline gazetteer builder & embedded/local dataset support.
- **Interfaces:**
  - `load_track(path: &Path) -> Result<Track>` (GPX, KML, FIT, NMEA)
  - `sync_photos_to_tracks(photos: &[PhotoTimestamp], tracks: &[Track], opts: &TrackSyncOptions) -> Vec<TrackMatch>`
  - `OfflineGeocoder::load_or_build(geonames_dir: &Path, cache_bin: &Path) -> Result<Self>` + `reverse_geocode(&self, lat: f64, lon: f64) -> Option<GeocodedPlace>`
  - `SrtmElevation::lookup(&self, lat: f64, lon: f64) -> Option<f64>`
  - `cluster_viewport(points: &[GeoMarker], bbox: BBox, zoom: u8) -> Vec<MapCluster>`
  - `export_gpx` / `export_kml` / `export_csv`

### Task 5: Persistent SQLite WAL + R-Tree Catalog Index (`grs-index`)
- **Owner:** Swarm worker `index-db`.
- **Files:** `crates/grs-index/Cargo.toml`, `crates/grs-index/src/{lib.rs, schema.rs, catalog.rs, favorites.rs, templates.rs, history.rs}`.
- **Interfaces:**
  - `CatalogDb::open(path: &Path) -> Result<Self>`
  - `CatalogDb::upsert_folder_delta(&self, root: &Path, entries: &[FileStat]) -> Result<DeltaPlan>` (returns only new/changed files to parse!)
  - `CatalogDb::commit_photos(&self, photos: &[PhotoRecord]) -> Result<usize>`
  - `CatalogDb::query(&self, filter: &CatalogFilter) -> Result<Vec<PhotoSummary>>` (uses R-Tree for bbox/radius!)
  - Undo/Redo batch stack, Map Favorites, Metadata Templates.

### Task 6: Production CLI & Reproducible Benchmark Suite (`grs-cli`)
- **Owner:** Swarm worker `bench-cli` (after Tasks 2–5 interfaces are locked, builds against them).
- **Files:** `crates/grs-cli/Cargo.toml`, `crates/grs-cli/src/{main.rs, corpus.rs, bench.rs, geosetter_probe.rs}`.
- **Deliverables:**
  - Full CLI subcommands (`scan`, `thumbs`, `tag`, `sync-gpx`, `geocode`, `sync-buddy`, `export`, `bench-corpus`, `bench-run`).
  - Reproducible generator of realistic heavy photo corpora (24–60 MP JPEGs with real EXIF/IFD1/MakerNotes/IPTC/XMP, multi-IFD DNG/RAW-like files with embedded JPEG preview + 30 MB sensor strip payload, 50,000-point GPX tracks, Cyrillic path fixtures).
  - Head-to-head real measured benchmarks `B1`–`B6` against installed `GeoSetter 3.5.3` / bundled `ExifTool 10.96` & `dcrawlib`/`ielib32` reference workflows, emitting machine-readable `benchmarks/results.json` and human-readable `BENCHMARKS.md`.

### Task 7: Tauri v2 Desktop App + React 19 + MapLibre GL JS v5 + Theme Engine (`grs-desktop` + `ui/`)
- **Owner:** Swarm worker `desktop-ui` (owning `crates/grs-desktop/` and `ui/`).
- **Deliverables:**
  - `Tauri v2` backend with `register_asynchronous_uri_scheme_protocol("thumb")` and `register_asynchronous_uri_scheme_protocol("preview")`, binary/batched `Channel` streaming, full command surface (scan, filter, query, save, undo/redo, GPX sync, offline reverse geocode, buddy sync, export, templates, favorites, themes, live perf telemetry).
  - `ui/` workbench built strictly to `design-system/georustsetter/MASTER.md` + `ui-ux-pro-max`:
    - 3 built-in photography themes (`Darkroom Neutral`, `Daylight Studio`, `OLED Obsidian`) + custom JSON seed-token theme import/export/live preview.
    - Virtualized 60–120 FPS Photo Grid & Details Table (`@tanstack/react-virtual`), full keyboard navigation (`Arrow` keys, `Space` lightbox preview, `Ctrl+S` save, `Ctrl+Z`/`Ctrl+Y` undo/redo, `Ctrl+C`/`Ctrl+V` metadata copy/paste).
    - `MapLibre GL JS v5` WebGL2 map with clustered pins, GPX tracks, camera FOV azimuth cone (`icon-rotate`), draggable markers + keyboard/coordinate-input alternative, OSM/Satellite/Topo layer switcher, live photo↔map hover sync.
    - Live Metadata Inspector (`Fira Code` `tabular-nums`) with EXIF GPS, IPTC/XMP Location, Date Shift, Keywords, Rating, Offline Reverse Geocode button, Templates, and built-in Benchmark/Telemetry drawer.
  - Built & verified release bundle (`cargo tauri build` or `vite build` + `cargo build --release`) + headless UI/browser verification with screenshots!

### Task 8: Independent Verification, Full Release Build, Human Docs & GitHub Publish
- **Owner:** Swarm worker `verifier` + Coordinator final pass.
- **Verification Gate (`verification-before-completion`):**
  1. `cargo test --workspace --release` — 100% pass, 0 failures.
  2. `cargo clippy --workspace --all-targets -- -D warnings` — 0 warnings.
  3. `npm run build` & TypeScript `tsc --noEmit` in `ui/` — 0 errors.
  4. Real `exiftool` validation on GeoRustSetter-written JPEGs and `.xmp` sidecars — 0 errors, exact tag parity verified, `MakerNotes` intact.
  5. Full `B1`–`B6` benchmark suite run on release binary against `GeoSetter 3.5.3` baseline -> real measured numbers saved to `BENCHMARKS.md`.
  6. Live desktop launch & visual verification of all 3 themes + map + virtualized grid.
  7. Write crisp, zero-slop `README.md` (`dopamine-readme`) and `CHANGELOG.md` (`dopamine-changelog`).
  8. Create public repo `github.com/klanva/GeoRustSetter` via `gh repo create`, push clean git history, verify remote URL!
