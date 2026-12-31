import type {
  CameraInfo,
  FieldPatch,
  GeoPoint,
  MetadataPatch,
  PhotoRecord,
} from "../types/models";

export function formatCoordPair(lat: number, lon: number, decimals = 6): string {
  return `${lat.toFixed(decimals)}, ${lon.toFixed(decimals)}`;
}

/**
 * Smart Coordinate Parser: accepts Google Maps URLs (`@55.7558,37.6173,15z` or `q=55.7558,37.6173`),
 * DMS strings (`55°45'21"N 37°37'02"E`), or decimal pairs (`55.7558, 37.6173` / `55.7558 37.6173`).
 */
export function parseSmartCoordinates(input: string): { lat: number; lon: number } | null {
  const s = input.trim();
  if (!s) return null;

  const valid = (lat: number, lon: number) =>
    Number.isFinite(lat) &&
    Number.isFinite(lon) &&
    lat >= -90 &&
    lat <= 90 &&
    lon >= -180 &&
    lon <= 180
      ? { lat: Number(lat.toFixed(6)), lon: Number(lon.toFixed(6)) }
      : null;

  // 1. Google Maps URL `@lat,lon` or `?q=lat,lon` or `ll=lat,lon`
  const gmapsAt = /@(-?\d+(?:\.\d+)?),(-?\d+(?:\.\d+)?)/.exec(s);
  if (gmapsAt) {
    return valid(Number.parseFloat(gmapsAt[1]), Number.parseFloat(gmapsAt[2]));
  }
  const queryCoord = /[?&](?:q|ll|destination)=(-?\d+(?:\.\d+)?)[,\s]+(-?\d+(?:\.\d+)?)/.exec(s);
  if (queryCoord) {
    return valid(Number.parseFloat(queryCoord[1]), Number.parseFloat(queryCoord[2]));
  }

  // 2. DMS: e.g. 55°45'21.4"N 37°37'02.1"E (with optional hemisphere before or after)
  const dmsRegex =
    /([NSns])?\s*(\d{1,3})\s*[°d]\s*(\d{1,2})\s*['′m]\s*(\d{1,2}(?:\.\d+)?)\s*["″s]?\s*([NSns])?[,;\s]+([EWew])?\s*(\d{1,3})\s*[°d]\s*(\d{1,2})\s*['′m]\s*(\d{1,2}(?:\.\d+)?)\s*["″s]?\s*([EWew])?/;
  const dms = dmsRegex.exec(s);
  if (dms) {
    const latHemi = (dms[1] || dms[5] || "N").toUpperCase();
    const lonHemi = (dms[6] || dms[10] || "E").toUpperCase();
    let lat =
      Number.parseFloat(dms[2]) +
      Number.parseFloat(dms[3]) / 60 +
      Number.parseFloat(dms[4]) / 3600;
    let lon =
      Number.parseFloat(dms[7]) +
      Number.parseFloat(dms[8]) / 60 +
      Number.parseFloat(dms[9]) / 3600;
    if (latHemi === "S") lat = -lat;
    if (lonHemi === "W") lon = -lon;
    return valid(lat, lon);
  }

  // 3. Decimal pair with optional N/S/E/W: "55.7558, 37.6173" or "33.8688 S, 151.2093 E"
  const dec =
    /^\s*([NSns])?\s*(-?\d+(?:\.\d+)?)\s*°?\s*([NSns])?\s*[,;\s]+\s*([EWew])?\s*(-?\d+(?:\.\d+)?)\s*°?\s*([EWew])?\s*$/.exec(
      s,
    );
  if (dec) {
    let lat = Number.parseFloat(dec[2]);
    let lon = Number.parseFloat(dec[5]);
    const latH = (dec[1] || dec[3] || "").toUpperCase();
    const lonH = (dec[4] || dec[6] || "").toUpperCase();
    if (latH === "S" && lat > 0) lat = -lat;
    if (lonH === "W" && lon > 0) lon = -lon;
    return valid(lat, lon);
  }

  return null;
}

export function formatDms(deg: number, isLat: boolean): string {
  const hemi = isLat ? (deg >= 0 ? "N" : "S") : deg >= 0 ? "E" : "W";
  const abs = Math.abs(deg);
  const d = Math.floor(abs);
  const mFull = (abs - d) * 60;
  const m = Math.floor(mFull);
  const s = (mFull - m) * 60;
  return `${d}°${String(m).padStart(2, "0")}'${s.toFixed(1).padStart(4, "0")}"${hemi}`;
}

export function formatAltitude(alt: number | null | undefined): string {
  if (alt === null || alt === undefined || Number.isNaN(alt)) return "—";
  return `${alt >= 0 ? "" : ""}${alt.toFixed(1)} m`;
}

export function formatHeading(deg: number | null | undefined, ref?: string | null): string {
  if (deg === null || deg === undefined || Number.isNaN(deg)) return "—";
  const norm = ((deg % 360) + 360) % 360;
  const dirs = ["N", "NE", "E", "SE", "S", "SW", "W", "NW"];
  const compass = dirs[Math.round(norm / 45) % 8];
  const suffix = ref === "MagneticNorth" ? "M" : "T";
  return `${norm.toFixed(0)}° ${compass} (${suffix})`;
}

export function formatFileSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`;
}

export function formatTakenAt(takenAt: string | null | undefined): string {
  if (!takenAt) return "—";
  return takenAt.replace("T", " ").replace(/^(\d{4}):(\d{2}):(\d{2})/, "$1-$2-$3");
}

export function formatShutter(shutter: string | null | undefined): string {
  if (!shutter) return "";
  const trimmed = shutter.trim();
  if (!trimmed) return "";
  return trimmed.endsWith("s") || trimmed.endsWith("S") ? trimmed : `${trimmed}s`;
}

export function formatExposureShort(cam: CameraInfo): string {
  const parts: string[] = [];
  if (cam.focal_length_mm != null) {
    parts.push(`${Math.round(cam.focal_length_mm)}mm`);
  }
  if (cam.aperture != null) {
    parts.push(`f/${cam.aperture.toFixed(cam.aperture % 1 === 0 ? 0 : 1)}`);
  }
  if (cam.shutter) {
    parts.push(formatShutter(cam.shutter));
  }
  if (cam.iso != null) {
    parts.push(`ISO ${cam.iso}`);
  }
  return parts.join(" · ") || "No EXIF";
}

export function computeHorizontalFovDeg(cam: CameraInfo): number | null {
  const fl35 =
    cam.focal_length_35mm ??
    (cam.focal_length_mm != null ? cam.focal_length_mm * (cam.crop_factor ?? 1.0) : null);
  if (fl35 == null || fl35 <= 0.1) return null;
  return (2 * Math.atan(18 / fl35) * 180) / Math.PI;
}

export function haversineMeters(
  lat1: number,
  lon1: number,
  lat2: number,
  lon2: number,
): number {
  const R = 6371000;
  const toRad = (d: number) => (d * Math.PI) / 180;
  const dLat = toRad(lat2 - lat1);
  const dLon = toRad(lon2 - lon1);
  const a =
    Math.sin(dLat / 2) ** 2 +
    Math.cos(toRad(lat1)) * Math.cos(toRad(lat2)) * Math.sin(dLon / 2) ** 2;
  return 2 * R * Math.atan2(Math.sqrt(a), Math.sqrt(1 - a));
}

export function computeBearingDeg(
  lat1: number,
  lon1: number,
  lat2: number,
  lon2: number,
): number {
  const toRad = (d: number) => (d * Math.PI) / 180;
  const y = Math.sin(toRad(lon2 - lon1)) * Math.cos(toRad(lat2));
  const x =
    Math.cos(toRad(lat1)) * Math.sin(toRad(lat2)) -
    Math.sin(toRad(lat1)) * Math.cos(toRad(lat2)) * Math.cos(toRad(lon2 - lon1));
  return (((Math.atan2(y, x) * 180) / Math.PI) + 360) % 360;
}

function applyField<T>(current: T | null, fp: FieldPatch<T> | undefined): T | null {
  if (!fp || fp.op === "unchanged") return current;
  if (fp.op === "clear") return null;
  return fp.value;
}

export function mergePatch(base: MetadataPatch | undefined, next: MetadataPatch): MetadataPatch {
  const out: MetadataPatch = { ...(base ?? {}) };

  const fieldKeys = [
    "lat",
    "lon",
    "altitude_m",
    "heading_deg",
    "heading_ref",
    "dest_lat",
    "dest_lon",
    "sublocation",
    "city",
    "state",
    "country",
    "country_code",
    "caption",
    "title",
    "rating",
    "tz_offset",
  ] as const;

  for (const key of fieldKeys) {
    const incoming = next[key];
    if (incoming && incoming.op !== "unchanged") {
      // eslint-disable-next-line @typescript-eslint/no-explicit-any
      (out as any)[key] = incoming;
    }
  }

  if (next.keywords_replace !== undefined && next.keywords_replace !== null) {
    out.keywords_replace = [...next.keywords_replace];
    out.keywords_add = [];
    out.keywords_remove = [];
  } else {
    if (next.keywords_add && next.keywords_add.length > 0) {
      out.keywords_add = Array.from(new Set([...(out.keywords_add ?? []), ...next.keywords_add]));
    }
    if (next.keywords_remove && next.keywords_remove.length > 0) {
      out.keywords_remove = Array.from(
        new Set([...(out.keywords_remove ?? []), ...next.keywords_remove]),
      );
    }
  }

  if (next.foreign_keys_replace !== undefined && next.foreign_keys_replace !== null) {
    out.foreign_keys_replace = [...next.foreign_keys_replace];
    out.foreign_keys_add = [];
  } else if (next.foreign_keys_add && next.foreign_keys_add.length > 0) {
    out.foreign_keys_add = Array.from(
      new Set([...(out.foreign_keys_add ?? []), ...next.foreign_keys_add]),
    );
  }

  if (next.date_shift_secs != null && next.date_shift_secs !== 0) {
    out.date_shift_secs = (out.date_shift_secs ?? 0) + next.date_shift_secs;
  }

  return out;
}

export function isPatchNonEmpty(patch: MetadataPatch | undefined): boolean {
  if (!patch) return false;
  const fieldKeys = [
    "lat",
    "lon",
    "altitude_m",
    "heading_deg",
    "heading_ref",
    "dest_lat",
    "dest_lon",
    "sublocation",
    "city",
    "state",
    "country",
    "country_code",
    "caption",
    "title",
    "rating",
    "tz_offset",
  ] as const;

  for (const key of fieldKeys) {
    const fp = patch[key];
    if (fp && fp.op !== "unchanged") return true;
  }
  if (patch.keywords_replace != null) return true;
  if (patch.keywords_add && patch.keywords_add.length > 0) return true;
  if (patch.keywords_remove && patch.keywords_remove.length > 0) return true;
  if (patch.foreign_keys_replace != null) return true;
  if (patch.foreign_keys_add && patch.foreign_keys_add.length > 0) return true;
  if (patch.date_shift_secs != null && patch.date_shift_secs !== 0) return true;
  return false;
}

export function applyPatchToRecord(
  record: PhotoRecord,
  patch: MetadataPatch | undefined,
): PhotoRecord {
  if (!patch || !isPatchNonEmpty(patch)) return record;

  const lat = applyField(record.geo?.lat ?? null, patch.lat);
  const lon = applyField(record.geo?.lon ?? null, patch.lon);

  let geo: GeoPoint | null = null;
  if (lat !== null && lon !== null) {
    geo = {
      lat,
      lon,
      altitude_m: applyField(record.geo?.altitude_m ?? null, patch.altitude_m),
      heading_deg: applyField(record.geo?.heading_deg ?? null, patch.heading_deg),
      heading_ref: applyField(record.geo?.heading_ref ?? null, patch.heading_ref),
      dest_lat: applyField(record.geo?.dest_lat ?? null, patch.dest_lat),
      dest_lon: applyField(record.geo?.dest_lon ?? null, patch.dest_lon),
      gps_timestamp_utc: record.geo?.gps_timestamp_utc ?? null,
    };
  }

  let keywords = [...record.editorial.keywords];
  if (patch.keywords_replace != null) {
    keywords = [...patch.keywords_replace];
  } else {
    if (patch.keywords_add?.length) {
      keywords = Array.from(new Set([...keywords, ...patch.keywords_add]));
    }
    if (patch.keywords_remove?.length) {
      const rm = new Set(patch.keywords_remove);
      keywords = keywords.filter((k) => !rm.has(k));
    }
  }

  let foreign_keys = [...record.editorial.foreign_keys];
  if (patch.foreign_keys_replace != null) {
    foreign_keys = [...patch.foreign_keys_replace];
  } else if (patch.foreign_keys_add?.length) {
    foreign_keys = Array.from(new Set([...foreign_keys, ...patch.foreign_keys_add]));
  }

  let taken_at = record.taken_at;
  let taken_at_unix_ms = record.taken_at_unix_ms;
  if (patch.date_shift_secs && taken_at_unix_ms != null) {
    taken_at_unix_ms = taken_at_unix_ms + patch.date_shift_secs * 1000;
    const d = new Date(taken_at_unix_ms);
    taken_at = d.toISOString().replace("T", " ").slice(0, 19);
  }

  return {
    ...record,
    taken_at,
    taken_at_unix_ms,
    tz_offset: applyField(record.tz_offset, patch.tz_offset),
    geo,
    location: {
      sublocation: applyField(record.location.sublocation, patch.sublocation),
      city: applyField(record.location.city, patch.city),
      state: applyField(record.location.state, patch.state),
      country: applyField(record.location.country, patch.country),
      country_code: applyField(record.location.country_code, patch.country_code),
    },
    editorial: {
      title: applyField(record.editorial.title, patch.title),
      caption: applyField(record.editorial.caption, patch.caption),
      rating: applyField(record.editorial.rating, patch.rating),
      keywords,
      foreign_keys,
    },
  };
}

export function extractCopyablePatch(record: PhotoRecord): MetadataPatch {
  return {
    lat: record.geo ? { op: "set", value: record.geo.lat } : { op: "unchanged" },
    lon: record.geo ? { op: "set", value: record.geo.lon } : { op: "unchanged" },
    altitude_m:
      record.geo?.altitude_m != null
        ? { op: "set", value: record.geo.altitude_m }
        : { op: "unchanged" },
    heading_deg:
      record.geo?.heading_deg != null
        ? { op: "set", value: record.geo.heading_deg }
        : { op: "unchanged" },
    heading_ref:
      record.geo?.heading_ref != null
        ? { op: "set", value: record.geo.heading_ref }
        : { op: "unchanged" },
    sublocation:
      record.location.sublocation != null
        ? { op: "set", value: record.location.sublocation }
        : { op: "unchanged" },
    city:
      record.location.city != null
        ? { op: "set", value: record.location.city }
        : { op: "unchanged" },
    state:
      record.location.state != null
        ? { op: "set", value: record.location.state }
        : { op: "unchanged" },
    country:
      record.location.country != null
        ? { op: "set", value: record.location.country }
        : { op: "unchanged" },
    country_code:
      record.location.country_code != null
        ? { op: "set", value: record.location.country_code }
        : { op: "unchanged" },
    keywords_replace:
      record.editorial.keywords.length > 0 ? [...record.editorial.keywords] : null,
  };
}
