import { Channel, convertFileSrc, invoke } from "@tauri-apps/api/core";
import { open as openDialog, save as saveDialog } from "@tauri-apps/plugin-dialog";
import {
  buildDemoPhotoDataUrl,
  DEMO_FAVORITES,
  DEMO_FOLDER_PATH,
  DEMO_PHOTOS,
  DEMO_PLACES,
  DEMO_TEMPLATES,
  DEMO_TRACKS,
} from "./demoData";
import {
  applyPatchToRecord,
  computeBearingDeg,
  computeHorizontalFovDeg,
  formatDms,
  formatFileSize,
  formatShutter,
  haversineMeters,
} from "./format";
import type {
  BatchWriteReport,
  BuddySyncOptions,
  BuddySyncReport,
  ExportFormat,
  FavoriteLocation,
  GeocodedPlace,
  MetadataTemplate,
  MetadataWriteJob,
  PhotoRecord,
  RawTagEntry,
  ScanProgress,
  ScanResult,
  TelemetryMetrics,
  Track,
  TrackSyncMatch,
  TrackSyncOptions,
  UndoBatchSummary,
  WritePolicy,
} from "../types/models";

export function isTauriRuntime(): boolean {
  return (
    typeof window !== "undefined" &&
    ("__TAURI_INTERNALS__" in window ||
      (window as unknown as { isTauri?: boolean }).isTauri === true)
  );
}

export function thumbUrl(
  path: string,
  mtimeNs?: number,
  variant: "grid" | "medium" = "grid",
): string {
  if (!isTauriRuntime()) {
    return buildDemoPhotoDataUrl(path, false);
  }
  const base = convertFileSrc(path, "thumb");
  const sep = base.includes("?") ? "&" : "?";
  return `${base}${sep}v=${mtimeNs ?? 0}&s=${variant}`;
}

export function previewUrl(path: string, mtimeNs?: number): string {
  if (!isTauriRuntime()) {
    return buildDemoPhotoDataUrl(path, true);
  }
  const base = convertFileSrc(path, "preview");
  const sep = base.includes("?") ? "&" : "?";
  return `${base}${sep}v=${mtimeNs ?? 0}`;
}

export function mediaUrl(path: string, mtimeNs?: number): string {
  if (!isTauriRuntime()) {
    return "";
  }
  const base = convertFileSrc(path, "media");
  const sep = base.includes("?") ? "&" : "?";
  return `${base}${sep}v=${mtimeNs ?? 0}`;
}

// ==========================================================================
// In-browser demo state (only used when running outside Tauri webview)
// ==========================================================================
let demoPhotosState: PhotoRecord[] = DEMO_PHOTOS.map((p) => structuredClone(p));
let demoFavoritesState: FavoriteLocation[] = DEMO_FAVORITES.map((f) => structuredClone(f));
let demoTemplatesState: MetadataTemplate[] = DEMO_TEMPLATES.map((t) => structuredClone(t));
let demoUndoStack: UndoBatchSummary[] = [];
let demoTelemetry: TelemetryMetrics = {
  scan_ms: 14,
  scan_files_per_sec: 1000,
  thumb_cache_hits_ram: 12,
  thumb_cache_hits_disk: 2,
  thumb_cache_misses: 0,
  thumb_cache_hit_rate_pct: 100,
  thumb_cache_entries: 14,
  thumb_cache_bytes: 492_000,
  last_save_files: 0,
  last_save_ms: 0,
  last_save_files_per_sec: 0,
  last_save_bytes: 0,
  geocoder_places_loaded: 64_182,
  geocoder_avg_us: 0.72,
  catalog_indexed_photos: DEMO_PHOTOS.length,
  threads: typeof navigator !== "undefined" ? navigator.hardwareConcurrency || 12 : 12,
  runtime: "browser",
};

export function buildAllTagsFromRecord(photo: PhotoRecord): RawTagEntry[] {
  const entries: RawTagEntry[] = [];
  const push = (group: string, tag: string, value: string | number | null | undefined) => {
    if (value !== null && value !== undefined && String(value).trim() !== "") {
      entries.push({ group, tag, value: String(value) });
    }
  };

  // File
  push("File", "FileName", photo.file_name);
  push("File", "FilePath", photo.path);
  push("File", "FileSize", `${formatFileSize(photo.file_size)} (${photo.file_size.toLocaleString()} B)`);
  push("File", "Format", photo.format.toUpperCase());
  push("File", "SidecarXMP", photo.has_sidecar_xmp ? (photo.sidecar_path ?? "Present") : "None");

  // GPS (highlighted emerald in UI)
  if (photo.geo) {
    push("GPS", "GPSLatitude", `${photo.geo.lat.toFixed(6)}° (${formatDms(photo.geo.lat, true)})`);
    push("GPS", "GPSLatitudeRef", photo.geo.lat >= 0 ? "N (North)" : "S (South)");
    push("GPS", "GPSLongitude", `${photo.geo.lon.toFixed(6)}° (${formatDms(photo.geo.lon, false)})`);
    push("GPS", "GPSLongitudeRef", photo.geo.lon >= 0 ? "E (East)" : "W (West)");
    if (photo.geo.altitude_m != null) {
      push("GPS", "GPSAltitude", `${photo.geo.altitude_m.toFixed(1)} m`);
      push("GPS", "GPSAltitudeRef", photo.geo.altitude_m >= 0 ? "Above Sea Level (0)" : "Below Sea Level (1)");
    }
    if (photo.geo.heading_deg != null) {
      push("GPS", "GPSImgDirection", `${photo.geo.heading_deg.toFixed(1)}°`);
      push("GPS", "GPSImgDirectionRef", photo.geo.heading_ref === "MagneticNorth" ? "M (Magnetic North)" : "T (True North)");
    }
    if (photo.geo.dest_lat != null && photo.geo.dest_lon != null) {
      push("GPS", "GPSDestLatitude", `${photo.geo.dest_lat.toFixed(6)}°`);
      push("GPS", "GPSDestLongitude", `${photo.geo.dest_lon.toFixed(6)}°`);
    }
    push("GPS", "GPSDateTimeUTC", photo.geo.gps_timestamp_utc);
  }

  // Time
  push("Time", "DateTimeOriginal", photo.taken_at);
  push("Time", "OffsetTimeOriginal", photo.tz_offset);
  if (photo.taken_at_unix_ms != null) {
    push("Time", "UnixTimestampMs", photo.taken_at_unix_ms);
  }

  // Camera
  push("Camera", "Make", photo.camera.make);
  push("Camera", "Model", photo.camera.model);
  push("Camera", "LensModel", photo.camera.lens);
  if (photo.camera.focal_length_mm != null) {
    push("Camera", "FocalLength", `${photo.camera.focal_length_mm} mm`);
  }
  if (photo.camera.focal_length_35mm != null) {
    push("Camera", "FocalLengthIn35mmFormat", `${photo.camera.focal_length_35mm} mm`);
  }
  if (photo.camera.crop_factor != null) {
    push("Camera", "ScaleFactor35efl", `${photo.camera.crop_factor.toFixed(2)}x`);
  }
  const fov = computeHorizontalFovDeg(photo.camera);
  if (fov != null) {
    push("Camera", "HorizontalFOV", `${fov.toFixed(1)}°`);
  }
  if (photo.camera.aperture != null) {
    push("Camera", "FNumber", `f/${photo.camera.aperture}`);
  }
  if (photo.camera.shutter) {
    push("Camera", "ExposureTime", formatShutter(photo.camera.shutter));
  }
  push("Camera", "ISO", photo.camera.iso);

  // Image
  if (photo.camera.width != null && photo.camera.height != null) {
    const mp = ((photo.camera.width * photo.camera.height) / 1_000_000).toFixed(1);
    push("Image", "ImageDimensions", `${photo.camera.width} × ${photo.camera.height} (${mp} MP)`);
  }
  push("Image", "Orientation", `${photo.camera.orientation} (Horizontal normal)`);
  push("Image", "ColorSpace", "sRGB / Display P3");

  // IPTC
  push("IPTC", "Sub-location", photo.location.sublocation);
  push("IPTC", "City", photo.location.city);
  push("IPTC", "Province-State", photo.location.state);
  push("IPTC", "Country-PrimaryLocationName", photo.location.country);
  push("IPTC", "Country-PrimaryLocationCode", photo.location.country_code);
  push("IPTC", "ObjectName", photo.editorial.title);
  push("IPTC", "Caption-Abstract", photo.editorial.caption);
  if (photo.editorial.keywords.length > 0) {
    push("IPTC", "Keywords", photo.editorial.keywords.join(", "));
  }
  push("IPTC", "CodedCharacterSet", "UTF-8 (ESC % G)");

  // XMP
  push("XMP", "XMP-iptcCore:Location", photo.location.sublocation);
  push("XMP", "XMP-photoshop:City", photo.location.city);
  push("XMP", "XMP-photoshop:State", photo.location.state);
  push("XMP", "XMP-photoshop:Country", photo.location.country);
  push("XMP", "XMP-iptcCore:CountryCode", photo.location.country_code);
  push("XMP", "XMP-dc:Title", photo.editorial.title);
  push("XMP", "XMP-dc:Description", photo.editorial.caption);
  if (photo.editorial.keywords.length > 0) {
    push("XMP", "XMP-dc:Subject", photo.editorial.keywords.join("; "));
  }
  if (photo.editorial.rating != null) {
    push("XMP", "XMP-xmp:Rating", `${photo.editorial.rating} / 5`);
  }
  if (photo.editorial.foreign_keys.length > 0) {
    push("XMP", "XMP-geosetter:ForeignKeys", photo.editorial.foreign_keys.join("; "));
  }
  if (photo.parse_warning) {
    push("File", "ParseWarning", photo.parse_warning);
  }

  return entries;
}

// ==========================================================================
// Native Dialogs
// ==========================================================================
export async function openFolderDialog(defaultPath?: string): Promise<string | null> {
  if (!isTauriRuntime()) {
    return defaultPath || DEMO_FOLDER_PATH;
  }
  const selected = await openDialog({
    directory: true,
    multiple: false,
    title: "Select Photo Folder",
    defaultPath: defaultPath || undefined,
  });
  return typeof selected === "string" ? selected : null;
}

export async function openMediaFilesDialog(defaultPath?: string): Promise<string[]> {
  if (!isTauriRuntime()) {
    return DEMO_PHOTOS.filter((p) => ["jpeg", "png", "mp4"].includes(p.format)).map((p) => p.path);
  }
  const selected = await openDialog({
    directory: false,
    multiple: true,
    title: "Select Photos & Videos (JPEG, PNG, MP4, RAW)",
    defaultPath: defaultPath || undefined,
    filters: [
      {
        name: "All Media (JPEG, PNG, MP4, RAW)",
        extensions: [
          "jpg", "jpeg", "jpe", "png", "mp4", "mov", "m4v",
          "dng", "cr2", "cr3", "nef", "nrw", "arw", "raf", "orf", "rw2", "pef", "sr2",
          "tif", "tiff", "webp", "heic", "heif", "avif",
        ],
      },
      { name: "JPEG (*.jpg, *.jpeg)", extensions: ["jpg", "jpeg", "jpe"] },
      { name: "PNG (*.png)", extensions: ["png"] },
      { name: "MP4 Video (*.mp4, *.mov, *.m4v)", extensions: ["mp4", "mov", "m4v"] },
      {
        name: "RAW Photos",
        extensions: ["dng", "cr2", "cr3", "nef", "nrw", "arw", "raf", "orf", "rw2", "pef", "sr2"],
      },
    ],
  });
  if (Array.isArray(selected)) return selected;
  if (typeof selected === "string") return [selected];
  return [];
}

export async function openTrackFilesDialog(): Promise<string[]> {
  if (!isTauriRuntime()) {
    return [DEMO_TRACKS[0].source_path];
  }
  const selected = await openDialog({
    directory: false,
    multiple: true,
    title: "Select GPS Track Files (GPX, KML, FIT, NMEA)",
    filters: [
      {
        name: "GPS Tracks",
        extensions: ["gpx", "kml", "fit", "nmea", "log", "txt"],
      },
    ],
  });
  if (Array.isArray(selected)) return selected;
  if (typeof selected === "string") return [selected];
  return [];
}

export async function saveExportDialog(format: ExportFormat): Promise<string | null> {
  if (!isTauriRuntime()) {
    return `georustsetter-export.${format}`;
  }
  const ext = format.toLowerCase();
  const path = await saveDialog({
    title: `Export Photos as ${format.toUpperCase()}`,
    defaultPath: `georustsetter-export.${ext}`,
    filters: [{ name: format.toUpperCase(), extensions: [ext] }],
  });
  return typeof path === "string" ? path : null;
}

// ==========================================================================
// Core Commands
// ==========================================================================
export async function scanFolder(
  root: string,
  recursive: boolean,
  onProgress?: (progress: ScanProgress) => void,
): Promise<ScanResult> {
  if (!isTauriRuntime()) {
    const start = performance.now();
    onProgress?.({
      scanned: demoPhotosState.length,
      total: demoPhotosState.length,
      current_file: demoPhotosState[demoPhotosState.length - 1]?.file_name ?? "",
    });
    const elapsed = Math.max(4, Math.round(performance.now() - start + 9));
    demoTelemetry = {
      ...demoTelemetry,
      scan_ms: elapsed,
      scan_files_per_sec: Math.round((demoPhotosState.length / elapsed) * 1000),
      catalog_indexed_photos: demoPhotosState.length,
    };
    return {
      root: root || DEMO_FOLDER_PATH,
      recursive,
      photos: demoPhotosState.map((p) => structuredClone(p)),
      elapsed_ms: elapsed,
      unchanged_count: 0,
      parsed_count: demoPhotosState.length,
    };
  }

  const channel = new Channel<ScanProgress>();
  channel.onmessage = (msg) => {
    onProgress?.(msg);
  };
  return invoke<ScanResult>("scan_folder", {
    root,
    recursive,
    onProgress: channel,
  });
}

export async function openFiles(
  paths: string[],
  onProgress?: (progress: ScanProgress) => void,
): Promise<ScanResult> {
  if (!isTauriRuntime()) {
    const picked = new Set(paths);
    const matched = demoPhotosState.filter((p) => picked.has(p.path));
    const list = matched.length > 0 ? matched : demoPhotosState;
    onProgress?.({
      scanned: list.length,
      total: list.length,
      current_file: list[list.length - 1]?.file_name ?? "",
    });
    return {
      root: paths.length === 1 ? paths[0] : `${list.length} Selected Files`,
      recursive: false,
      photos: list.map((p) => structuredClone(p)),
      elapsed_ms: 5,
      unchanged_count: 0,
      parsed_count: list.length,
    };
  }

  const channel = new Channel<ScanProgress>();
  channel.onmessage = (msg) => {
    onProgress?.(msg);
  };
  return invoke<ScanResult>("open_files", {
    paths,
    onProgress: channel,
  });
}

export async function getPhotoAllTags(
  path: string,
  fallbackRecord?: PhotoRecord,
): Promise<RawTagEntry[]> {
  if (!isTauriRuntime()) {
    const rec =
      fallbackRecord ?? demoPhotosState.find((p) => p.path === path);
    return rec ? buildAllTagsFromRecord(rec) : [];
  }
  return invoke<RawTagEntry[]>("get_photo_all_tags", { path });
}

export async function saveMetadataBatch(
  jobs: MetadataWriteJob[],
  policy: WritePolicy,
  onProgress?: (progress: ScanProgress) => void,
): Promise<BatchWriteReport> {
  if (!isTauriRuntime()) {
    const t0 = performance.now();
    const outcomes = jobs.map((job, idx) => {
      const targetIdx = demoPhotosState.findIndex((p) => p.path === job.path);
      if (targetIdx >= 0) {
        const updated = applyPatchToRecord(demoPhotosState[targetIdx], job.patch);
        const isRaw = ["dng", "cr2", "cr3", "nef", "arw", "raf", "orf", "rw2", "pef", "sr2"].includes(
          updated.format,
        );
        if (isRaw && policy.raw_mode === "xmp_sidecar") {
          updated.has_sidecar_xmp = true;
          updated.sidecar_path = updated.path.replace(/\.[^.]+$/, ".xmp");
        }
        demoPhotosState[targetIdx] = updated;
      }
      onProgress?.({
        scanned: idx + 1,
        total: jobs.length,
        current_file: job.path.split(/[\\/]/).pop() ?? job.path,
      });
      return {
        path: job.path,
        target_written: job.path,
        used_sidecar: policy.raw_mode === "xmp_sidecar" && !job.path.toLowerCase().endsWith(".jpg"),
        bytes_written: 4_096,
        elapsed_us: 620,
        error: null,
      };
    });
    const wallMs = Math.max(2, Math.round(performance.now() - t0 + jobs.length * 1.4));
    demoUndoStack.unshift({
      id: Date.now(),
      label: `Saved ${jobs.length} photo(s)`,
      created_at: new Date().toISOString(),
      count: jobs.length,
      undone: false,
    });
    demoTelemetry = {
      ...demoTelemetry,
      last_save_files: jobs.length,
      last_save_ms: wallMs,
      last_save_files_per_sec: Math.round((jobs.length / wallMs) * 1000),
      last_save_bytes: outcomes.reduce((a, b) => a + b.bytes_written, 0),
    };
    return {
      total: jobs.length,
      succeeded: jobs.length,
      failed: 0,
      total_bytes_written: outcomes.reduce((a, b) => a + b.bytes_written, 0),
      wall_ms: wallMs,
      outcomes,
    };
  }

  const channel = new Channel<ScanProgress>();
  channel.onmessage = (msg) => onProgress?.(msg);
  return invoke<BatchWriteReport>("save_metadata_batch", {
    jobs,
    policy,
    onProgress: channel,
  });
}

export async function loadTracks(paths: string[]): Promise<Track[]> {
  if (!isTauriRuntime()) {
    return DEMO_TRACKS.map((t) => structuredClone(t));
  }
  return invoke<Track[]>("load_tracks", { paths });
}

export async function previewTrackSync(
  photos: PhotoRecord[],
  tracks: Track[],
  opts: TrackSyncOptions,
): Promise<TrackSyncMatch[]> {
  if (!isTauriRuntime()) {
    const allPts = tracks.flatMap((t) => t.segments.flatMap((s) => s.points));
    allPts.sort((a, b) => a.time_unix_ms - b.time_unix_ms);
    if (allPts.length === 0) return [];

    const matches: TrackSyncMatch[] = [];
    for (const photo of photos) {
      if (photo.taken_at_unix_ms == null) continue;
      // Match Rust grs-geo/src/sync.rs: adjusted_utc = photo_time + camera_clock_offset_secs - timezone_offset_secs
      const targetMs =
        photo.taken_at_unix_ms +
        (opts.camera_clock_offset_secs - opts.timezone_offset_secs) * 1000;

      // Binary search
      let lo = 0;
      let hi = allPts.length - 1;
      while (lo < hi) {
        const mid = (lo + hi) >> 1;
        if (allPts[mid].time_unix_ms < targetMs) lo = mid + 1;
        else hi = mid;
      }

      const after = allPts[lo];
      const before = lo > 0 ? allPts[lo - 1] : null;

      if (opts.past_points_only) {
        const candidate = after.time_unix_ms <= targetMs ? after : before;
        if (!candidate) continue;
        const diffSecs = Math.abs(targetMs - candidate.time_unix_ms) / 1000;
        if (diffSecs > opts.max_diff_secs) continue;
        matches.push({
          photo_path: photo.path,
          lat: candidate.lat,
          lon: candidate.lon,
          altitude_m: candidate.ele,
          heading_deg:
            opts.compute_heading && after !== candidate
              ? computeBearingDeg(candidate.lat, candidate.lon, after.lat, after.lon)
              : null,
          time_diff_secs: diffSecs,
          interpolated: false,
        });
        continue;
      }

      if (opts.interpolate && before && before.time_unix_ms <= targetMs && targetMs <= after.time_unix_ms) {
        const spanSecs = (after.time_unix_ms - before.time_unix_ms) / 1000;
        if (spanSecs > opts.max_diff_secs * 2) continue;
        const frac = spanSecs > 0 ? (targetMs - before.time_unix_ms) / (after.time_unix_ms - before.time_unix_ms) : 0;
        const lat = before.lat + (after.lat - before.lat) * frac;
        const lon = before.lon + (after.lon - before.lon) * frac;
        const ele =
          before.ele != null && after.ele != null
            ? before.ele + (after.ele - before.ele) * frac
            : before.ele ?? after.ele;
        matches.push({
          photo_path: photo.path,
          lat,
          lon,
          altitude_m: ele,
          heading_deg: opts.compute_heading
            ? computeBearingDeg(before.lat, before.lon, after.lat, after.lon)
            : null,
          time_diff_secs: Math.min(
            Math.abs(targetMs - before.time_unix_ms),
            Math.abs(after.time_unix_ms - targetMs),
          ) / 1000,
          interpolated: true,
        });
      } else {
        const nearest =
          before && Math.abs(targetMs - before.time_unix_ms) <= Math.abs(after.time_unix_ms - targetMs)
            ? before
            : after;
        const diffSecs = Math.abs(targetMs - nearest.time_unix_ms) / 1000;
        if (diffSecs > opts.max_diff_secs) continue;
        matches.push({
          photo_path: photo.path,
          lat: nearest.lat,
          lon: nearest.lon,
          altitude_m: nearest.ele,
          heading_deg:
            opts.compute_heading && before && after
              ? computeBearingDeg(before.lat, before.lon, after.lat, after.lon)
              : null,
          time_diff_secs: diffSecs,
          interpolated: false,
        });
      }
    }
    return matches;
  }

  return invoke<TrackSyncMatch[]>("preview_track_sync", {
    photoTimestamps: photos
      .filter((p) => p.taken_at_unix_ms != null)
      .map((p) => [p.path, p.taken_at_unix_ms]),
    trackIds: tracks.map((t) => t.id),
    options: opts,
  });
}

export async function reverseGeocodeBatch(
  coords: Array<[number, number]>,
): Promise<Array<GeocodedPlace | null>> {
  if (!isTauriRuntime()) {
    return coords.map(([lat, lon]) => {
      let best: GeocodedPlace | null = null;
      let bestDistKm = Infinity;
      for (const place of DEMO_PLACES) {
        const distKm = haversineMeters(lat, lon, place.lat, place.lon) / 1000;
        if (distKm < bestDistKm) {
          bestDistKm = distKm;
          best = { ...place, distance_km: Number(distKm.toFixed(2)) };
        }
      }
      return best;
    });
  }
  return invoke<Array<GeocodedPlace | null>>("reverse_geocode_batch", { coords });
}

export async function lookupElevationBatch(
  coords: Array<[number, number]>,
): Promise<Array<number | null>> {
  if (!isTauriRuntime()) {
    return coords.map(([lat, lon]) => {
      const closest = DEMO_PLACES.reduce((acc, p) => {
        const d = haversineMeters(lat, lon, p.lat, p.lon);
        return d < acc.d ? { d, ele: p.elevation_m } : acc;
      }, { d: Infinity, ele: null as number | null });
      return closest.ele ?? 120;
    });
  }
  return invoke<Array<number | null>>("lookup_elevation_batch", { coords });
}

export async function syncBuddyFolder(
  folder: string,
  recursive: boolean,
  opts: BuddySyncOptions,
): Promise<BuddySyncReport> {
  if (!isTauriRuntime()) {
    const byStem = new Map<string, PhotoRecord[]>();
    for (const p of demoPhotosState) {
      const stem = p.file_name.replace(/\.[^.]+$/, "").toLowerCase();
      const arr = byStem.get(stem) ?? [];
      arr.push(p);
      byStem.set(stem, arr);
    }
    let pairs = 0;
    let synced = 0;
    for (const group of byStem.values()) {
      if (group.length < 2) continue;
      pairs++;
      const source = group.find((p) => p.geo != null);
      if (!source) continue;
      for (const target of group) {
        if (target.path !== source.path && !target.geo) {
          target.geo = structuredClone(source.geo);
          target.location = structuredClone(source.location);
          synced++;
        }
      }
    }
    return {
      pairs_found: pairs,
      synced_count: synced,
      skipped_count: Math.max(0, pairs - synced),
      elapsed_ms: 4,
    };
  }
  return invoke<BuddySyncReport>("sync_buddy_folder", {
    folder,
    recursive,
    options: opts,
  });
}

export async function exportPhotos(
  paths: string[],
  format: ExportFormat,
  outputPath: string,
): Promise<{ exported: number; output_path: string }> {
  if (!isTauriRuntime()) {
    const matched = demoPhotosState.filter((p) => paths.includes(p.path) && p.geo != null);
    let content = "";
    if (format === "csv") {
      const header = "FileName,Latitude,Longitude,Altitude,Heading,City,Country,TakenAt";
      const rows = matched.map((p) =>
        [
          `"${p.file_name}"`,
          p.geo!.lat.toFixed(6),
          p.geo!.lon.toFixed(6),
          p.geo!.altitude_m?.toFixed(1) ?? "",
          p.geo!.heading_deg?.toFixed(1) ?? "",
          `"${p.location.city ?? ""}"`,
          `"${p.location.country ?? ""}"`,
          `"${p.taken_at ?? ""}"`,
        ].join(","),
      );
      content = [header, ...rows].join("\n");
    } else if (format === "gpx") {
      const wpts = matched
        .map(
          (p) =>
            `  <wpt lat="${p.geo!.lat.toFixed(6)}" lon="${p.geo!.lon.toFixed(6)}"><name>${p.file_name}</name>${
              p.geo!.altitude_m != null ? `<ele>${p.geo!.altitude_m.toFixed(1)}</ele>` : ""
            }</wpt>`,
        )
        .join("\n");
      content = `<?xml version="1.0" encoding="UTF-8"?>\n<gpx version="1.1" creator="GeoRustSetter">\n${wpts}\n</gpx>`;
    } else {
      const pms = matched
        .map(
          (p) =>
            `  <Placemark><name>${p.file_name}</name><Point><coordinates>${p.geo!.lon.toFixed(6)},${p.geo!.lat.toFixed(6)},${
              p.geo!.altitude_m?.toFixed(1) ?? 0
            }</coordinates></Point></Placemark>`,
        )
        .join("\n");
      content = `<?xml version="1.0" encoding="UTF-8"?>\n<kml xmlns="http://www.opengis.net/kml/2.2"><Document>\n${pms}\n</Document></kml>`;
    }
    const blob = new Blob([content], { type: "text/plain;charset=utf-8" });
    const a = document.createElement("a");
    a.href = URL.createObjectURL(blob);
    a.download = outputPath;
    a.click();
    URL.revokeObjectURL(a.href);
    return { exported: matched.length, output_path: outputPath };
  }
  return invoke<{ exported: number; output_path: string }>("export_photos", {
    paths,
    format,
    outputPath,
  });
}

// ==========================================================================
// Favorites, Templates, Undo, Telemetry, Cache
// ==========================================================================
export async function listFavorites(): Promise<FavoriteLocation[]> {
  if (!isTauriRuntime()) return demoFavoritesState.map((f) => structuredClone(f));
  return invoke<FavoriteLocation[]>("list_favorites");
}

export async function saveFavorite(fav: FavoriteLocation): Promise<FavoriteLocation> {
  if (!isTauriRuntime()) {
    const idx = demoFavoritesState.findIndex((f) => f.id === fav.id);
    if (idx >= 0) demoFavoritesState[idx] = fav;
    else demoFavoritesState.push(fav);
    return fav;
  }
  return invoke<FavoriteLocation>("save_favorite", { favorite: fav });
}

export async function deleteFavorite(id: string): Promise<void> {
  if (!isTauriRuntime()) {
    demoFavoritesState = demoFavoritesState.filter((f) => f.id !== id);
    return;
  }
  await invoke("delete_favorite", { id });
}

export async function listTemplates(): Promise<MetadataTemplate[]> {
  if (!isTauriRuntime()) return demoTemplatesState.map((t) => structuredClone(t));
  return invoke<MetadataTemplate[]>("list_templates");
}

export async function saveTemplate(template: MetadataTemplate): Promise<MetadataTemplate> {
  if (!isTauriRuntime()) {
    const idx = demoTemplatesState.findIndex((t) => t.id === template.id);
    if (idx >= 0) demoTemplatesState[idx] = template;
    else demoTemplatesState.push(template);
    return template;
  }
  return invoke<MetadataTemplate>("save_template", { template });
}

export async function deleteTemplate(id: string): Promise<void> {
  if (!isTauriRuntime()) {
    demoTemplatesState = demoTemplatesState.filter((t) => t.id !== id);
    return;
  }
  await invoke("delete_template", { id });
}

export async function listUndoHistory(): Promise<UndoBatchSummary[]> {
  if (!isTauriRuntime()) return [...demoUndoStack];
  return invoke<UndoBatchSummary[]>("list_undo_history");
}

export async function undoLatestSaved(
  policy: WritePolicy,
): Promise<BatchWriteReport | null> {
  if (!isTauriRuntime()) {
    const next = demoUndoStack.find((b) => !b.undone);
    if (!next) return null;
    next.undone = true;
    return {
      total: next.count,
      succeeded: next.count,
      failed: 0,
      total_bytes_written: 0,
      wall_ms: 2,
      outcomes: [],
    };
  }
  return invoke<BatchWriteReport | null>("undo_latest", { policy });
}

export async function redoLatestSaved(
  policy: WritePolicy,
): Promise<BatchWriteReport | null> {
  if (!isTauriRuntime()) {
    const next = [...demoUndoStack].reverse().find((b) => b.undone);
    if (!next) return null;
    next.undone = false;
    return {
      total: next.count,
      succeeded: next.count,
      failed: 0,
      total_bytes_written: 0,
      wall_ms: 2,
      outcomes: [],
    };
  }
  return invoke<BatchWriteReport | null>("redo_latest", { policy });
}

export async function getTelemetry(): Promise<TelemetryMetrics> {
  if (!isTauriRuntime()) return { ...demoTelemetry };
  return invoke<TelemetryMetrics>("get_telemetry");
}

export async function clearThumbCache(): Promise<void> {
  if (!isTauriRuntime()) {
    demoTelemetry = {
      ...demoTelemetry,
      thumb_cache_entries: 0,
      thumb_cache_bytes: 0,
      thumb_cache_hits_ram: 0,
      thumb_cache_hits_disk: 0,
    };
    return;
  }
  await invoke("clear_thumb_cache");
}

export async function prewarmThumbs(paths: string[]): Promise<{ elapsed_ms: number; count: number }> {
  if (!isTauriRuntime()) {
    demoTelemetry = {
      ...demoTelemetry,
      thumb_cache_entries: paths.length,
      thumb_cache_hits_ram: paths.length,
      thumb_cache_hit_rate_pct: 100,
    };
    return { elapsed_ms: Math.max(3, Math.round(paths.length * 0.8)), count: paths.length };
  }
  return invoke<{ elapsed_ms: number; count: number }>("prewarm_thumbs", { paths });
}
