export type PhotoFormat =
  | "jpeg"
  | "tiff"
  | "dng"
  | "cr2"
  | "cr3"
  | "nef"
  | "arw"
  | "raf"
  | "orf"
  | "rw2"
  | "pef"
  | "sr2"
  | "heic"
  | "avif"
  | "png"
  | "webp"
  | "mp4"
  | "mov"
  | "other";

export type HeadingRef = "TrueNorth" | "MagneticNorth";

export interface GeoPoint {
  lat: number;
  lon: number;
  altitude_m: number | null;
  heading_deg: number | null;
  heading_ref: HeadingRef | null;
  dest_lat: number | null;
  dest_lon: number | null;
  gps_timestamp_utc: string | null;
}

export interface LocationInfo {
  sublocation: string | null;
  city: string | null;
  state: string | null;
  country: string | null;
  country_code: string | null;
}

export interface CameraInfo {
  make: string | null;
  model: string | null;
  lens: string | null;
  focal_length_mm: number | null;
  focal_length_35mm: number | null;
  crop_factor: number | null;
  aperture: number | null;
  shutter: string | null;
  iso: number | null;
  orientation: number;
  width: number | null;
  height: number | null;
}

export interface EditorialInfo {
  title: string | null;
  caption: string | null;
  keywords: string[];
  rating: number | null;
  foreign_keys: string[];
}

export interface PhotoRecord {
  path: string;
  file_name: string;
  file_size: number;
  mtime_ns: number;
  format: PhotoFormat;
  has_sidecar_xmp: boolean;
  sidecar_path: string | null;
  taken_at: string | null;
  taken_at_unix_ms: number | null;
  tz_offset: string | null;
  geo: GeoPoint | null;
  location: LocationInfo;
  camera: CameraInfo;
  editorial: EditorialInfo;
  parse_warning: string | null;
}

export type FieldPatch<T> =
  | { op: "unchanged" }
  | { op: "set"; value: T }
  | { op: "clear" };

export interface MetadataPatch {
  lat?: FieldPatch<number>;
  lon?: FieldPatch<number>;
  altitude_m?: FieldPatch<number>;
  heading_deg?: FieldPatch<number>;
  heading_ref?: FieldPatch<HeadingRef>;
  dest_lat?: FieldPatch<number>;
  dest_lon?: FieldPatch<number>;
  sublocation?: FieldPatch<string>;
  city?: FieldPatch<string>;
  state?: FieldPatch<string>;
  country?: FieldPatch<string>;
  country_code?: FieldPatch<string>;
  caption?: FieldPatch<string>;
  title?: FieldPatch<string>;
  rating?: FieldPatch<number>;
  keywords_replace?: string[] | null;
  keywords_add?: string[];
  keywords_remove?: string[];
  foreign_keys_add?: string[];
  foreign_keys_replace?: string[] | null;
  date_shift_secs?: number | null;
  tz_offset?: FieldPatch<string>;
}

export type JpegWriteMode =
  | "surgical_segment_splice"
  | "in_place_xmp_if_fits"
  | "exif_tool_fallback";

export type RawWriteMode = "xmp_sidecar" | "exif_tool_embedded";

export interface WritePolicy {
  jpeg_mode: JpegWriteMode;
  raw_mode: RawWriteMode;
  dng_use_sidecar: boolean;
  preserve_mtime: boolean;
  create_backup: boolean;
  write_dual_iptc_xmp: boolean;
  iptc_utf8: boolean;
  auto_add_location_to_keywords: boolean;
  copy_taken_to_all_dates: boolean;
}

export interface MetadataWriteJob {
  path: string;
  patch: MetadataPatch;
}

export interface FileWriteOutcome {
  path: string;
  target_written: string;
  used_sidecar: boolean;
  bytes_written: number;
  elapsed_us: number;
  error: string | null;
}

export interface BatchWriteReport {
  total: number;
  succeeded: number;
  failed: number;
  total_bytes_written: number;
  wall_ms: number;
  outcomes: FileWriteOutcome[];
}

export interface ScanProgress {
  scanned: number;
  total: number;
  current_file: string;
}

export interface ScanResult {
  root: string;
  recursive: boolean;
  photos: PhotoRecord[];
  elapsed_ms: number;
  unchanged_count: number;
  parsed_count: number;
}

export interface TrackPoint {
  lat: number;
  lon: number;
  ele: number | null;
  time_unix_ms: number;
}

export interface TrackSegment {
  points: TrackPoint[];
}

export interface Track {
  id: string;
  name: string;
  source_path: string;
  color: string;
  point_count: number;
  segments: TrackSegment[];
}

export interface TrackSyncOptions {
  max_diff_secs: number;
  interpolate: boolean;
  past_points_only: boolean;
  compute_heading: boolean;
  camera_clock_offset_secs: number;
  timezone_offset_secs: number;
}

export interface TrackSyncMatch {
  photo_path: string;
  lat: number;
  lon: number;
  altitude_m: number | null;
  heading_deg: number | null;
  time_diff_secs: number;
  interpolated: boolean;
}

export interface GeocodedPlace {
  name: string;
  admin1_name: string | null;
  country_name: string;
  country_code: string;
  timezone: string | null;
  elevation_m: number | null;
  population: number;
  lat: number;
  lon: number;
  distance_km: number;
}

export interface FavoriteLocation {
  id: string;
  name: string;
  lat: number;
  lon: number;
  altitude_m: number | null;
  radius_m: number;
  sublocation: string | null;
  city: string | null;
  state: string | null;
  country: string | null;
  country_code: string | null;
}

export interface MetadataTemplate {
  id: string;
  name: string;
  patch: MetadataPatch;
  updated_at: string;
}

export interface UndoBatchSummary {
  id: number;
  label: string;
  created_at: string;
  count: number;
  undone: boolean;
}

export type GpsFilter = "all" | "tagged" | "untagged";
export type SortField = "file_name" | "taken_at" | "file_size" | "city" | "rating";
export type ExportFormat = "gpx" | "kml" | "csv";

export interface BuddySyncOptions {
  match_prefix_len: number | null;
  require_same_date: boolean;
  direction: "raw_to_jpeg" | "jpeg_to_raw" | "bidirectional_newest";
}

export interface BuddySyncReport {
  pairs_found: number;
  synced_count: number;
  skipped_count: number;
  elapsed_ms: number;
}

export interface TelemetryMetrics {
  scan_ms: number;
  scan_files_per_sec: number;
  thumb_cache_hits_ram: number;
  thumb_cache_hits_disk: number;
  thumb_cache_misses: number;
  thumb_cache_hit_rate_pct: number;
  thumb_cache_entries: number;
  thumb_cache_bytes: number;
  last_save_files: number;
  last_save_ms: number;
  last_save_files_per_sec: number;
  last_save_bytes: number;
  geocoder_places_loaded: number;
  geocoder_avg_us: number;
  catalog_indexed_photos: number;
  threads: number;
  runtime: "tauri" | "browser";
}

export interface ToastMessage {
  id: string;
  kind: "info" | "success" | "warning" | "error";
  title: string;
  detail?: string;
}

export interface RawTagEntry {
  group: string;
  tag: string;
  value: string;
}

export const RAW_FORMATS: ReadonlySet<PhotoFormat> = new Set([
  "dng",
  "cr2",
  "cr3",
  "nef",
  "arw",
  "raf",
  "orf",
  "rw2",
  "pef",
  "sr2",
]);

export const VIDEO_FORMATS: ReadonlySet<PhotoFormat> = new Set(["mp4", "mov"]);

export function isRawFormat(fmt: PhotoFormat): boolean {
  return RAW_FORMATS.has(fmt);
}

export function isVideoFormat(fmt: PhotoFormat): boolean {
  return VIDEO_FORMATS.has(fmt);
}

export function createEmptyPatch(): MetadataPatch {
  return {
    lat: { op: "unchanged" },
    lon: { op: "unchanged" },
    altitude_m: { op: "unchanged" },
    heading_deg: { op: "unchanged" },
    heading_ref: { op: "unchanged" },
    dest_lat: { op: "unchanged" },
    dest_lon: { op: "unchanged" },
    sublocation: { op: "unchanged" },
    city: { op: "unchanged" },
    state: { op: "unchanged" },
    country: { op: "unchanged" },
    country_code: { op: "unchanged" },
    caption: { op: "unchanged" },
    title: { op: "unchanged" },
    rating: { op: "unchanged" },
    keywords_replace: null,
    keywords_add: [],
    keywords_remove: [],
    foreign_keys_add: [],
    foreign_keys_replace: null,
    date_shift_secs: null,
    tz_offset: { op: "unchanged" },
  };
}
