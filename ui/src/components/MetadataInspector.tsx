import React, { useEffect, useMemo, useState } from "react";
import {
  AlertTriangle,
  CalendarClock,
  Camera,
  ChevronDown,
  ChevronRight,
  ClipboardCopy,
  ClipboardPaste,
  Compass,
  FileText,
  Globe,
  HardDrive,
  ListTree,
  MapPin,
  Mountain,
  Plus,
  RotateCcw,
  Search,
  ShieldOff,
  Star,
  Tag,
  Trash2,
  X,
} from "lucide-react";
import {
  applyPatchToRecord,
  computeHorizontalFovDeg,
  formatDms,
  formatFileSize,
  formatShutter,
  formatTakenAt,
  parseSmartCoordinates,
} from "../lib/format";
import { buildAllTagsFromRecord, getPhotoAllTags } from "../lib/tauriApi";
import { useAppStore } from "../store/useAppStore";
import type { HeadingRef, MetadataPatch, RawTagEntry } from "../types/models";

const TAG_GROUP_ORDER = ["GPS", "Time", "Camera", "Image", "IPTC", "XMP", "File"];

function isFieldModified(patch: MetadataPatch | undefined, key: keyof MetadataPatch): boolean {
  if (!patch) return false;
  const val = patch[key];
  if (val == null) return false;
  if (typeof val === "object" && "op" in val) {
    return val.op !== "unchanged";
  }
  if (Array.isArray(val)) return val.length > 0;
  if (typeof val === "number") return val !== 0;
  return true;
}

function isTagDirty(tag: RawTagEntry, patch: MetadataPatch | undefined): boolean {
  if (!patch) return false;
  const t = tag.tag.toLowerCase();
  if ((t.includes("latitude") || t === "gpslatituderef") && isFieldModified(patch, "lat")) return true;
  if ((t.includes("longitude") || t === "gpslongituderef") && isFieldModified(patch, "lon")) return true;
  if (t.includes("altitude") && isFieldModified(patch, "altitude_m")) return true;
  if (t.includes("direction") && isFieldModified(patch, "heading_deg")) return true;
  if ((t.includes("sub-location") || t.endsWith(":location")) && isFieldModified(patch, "sublocation")) return true;
  if (t.includes("city") && isFieldModified(patch, "city")) return true;
  if ((t.includes("state") || t.includes("province")) && isFieldModified(patch, "state")) return true;
  if (t.includes("countrycode") || t.includes("primarylocationcode")) {
    return isFieldModified(patch, "country_code");
  }
  if (t.includes("country") && isFieldModified(patch, "country")) return true;
  if ((t.includes("title") || t === "objectname") && isFieldModified(patch, "title")) return true;
  if ((t.includes("caption") || t.includes("description")) && isFieldModified(patch, "caption")) return true;
  if (t.includes("rating") && isFieldModified(patch, "rating")) return true;
  if ((t.includes("keyword") || t.includes("subject")) && (patch.keywords_replace != null || (patch.keywords_add?.length ?? 0) > 0 || (patch.keywords_remove?.length ?? 0) > 0)) {
    return true;
  }
  if (t.includes("foreignkeys") && (patch.foreign_keys_replace != null || (patch.foreign_keys_add?.length ?? 0) > 0)) {
    return true;
  }
  if (t.includes("datetime") && (patch.date_shift_secs ?? 0) !== 0) return true;
  if (t.includes("offsettime") && isFieldModified(patch, "tz_offset")) return true;
  return false;
}

const SectionHeader: React.FC<{
  icon: React.ReactNode;
  title: string;
  badge?: string;
  open: boolean;
  onToggle: () => void;
  accentColor?: string;
}> = ({ icon, title, badge, open, onToggle, accentColor }) => (
  <button
    type="button"
    onClick={onToggle}
    aria-expanded={open}
    className="w-full flex items-center justify-between px-3 py-2 text-left grs-transition hover:bg-[var(--hover)]"
    style={{ backgroundColor: "var(--elevated)" }}
  >
    <span className="inline-flex items-center gap-1.5 text-[11px] font-semibold uppercase tracking-wider">
      <span style={{ color: accentColor ?? "var(--muted)" }}>{icon}</span>
      <span>{title}</span>
      {badge && (
        <span
          className="px-1.5 py-0.2 rounded font-mono-num text-[10px] normal-case"
          style={{ backgroundColor: "var(--surface)", color: accentColor ?? "var(--muted)" }}
        >
          {badge}
        </span>
      )}
    </span>
    {open ? (
      <ChevronDown className="w-3.5 h-3.5" style={{ color: "var(--muted)" }} aria-hidden="true" />
    ) : (
      <ChevronRight className="w-3.5 h-3.5" style={{ color: "var(--muted)" }} aria-hidden="true" />
    )}
  </button>
);

export const MetadataInspector: React.FC = () => {
  const photos = useAppStore((s) => s.photos);
  const dirtyPatches = useAppStore((s) => s.dirtyPatches);
  const activePath = useAppStore((s) => s.activePath);
  const selectedPaths = useAppStore((s) => s.selectedPaths);
  const writePolicy = useAppStore((s) => s.writePolicy);
  const setWritePolicy = useAppStore((s) => s.setWritePolicy);
  const patchPaths = useAppStore((s) => s.patchPaths);
  const revertPaths = useAppStore((s) => s.revertPaths);
  const copyActiveMetadata = useAppStore((s) => s.copyActiveMetadata);
  const pasteMetadataToSelected = useAppStore((s) => s.pasteMetadataToSelected);
  const reverseGeocodeTarget = useAppStore((s) => s.reverseGeocodeTarget);
  const lookupElevationTarget = useAppStore((s) => s.lookupElevationTarget);
  const pushToast = useAppStore((s) => s.pushToast);

  const basePhoto = useMemo(
    () => (activePath ? photos.find((p) => p.path === activePath) ?? null : null),
    [photos, activePath],
  );
  const activePatch = activePath ? dirtyPatches[activePath] : undefined;
  const photo = useMemo(
    () => (basePhoto ? applyPatchToRecord(basePhoto, activePatch) : null),
    [basePhoto, activePatch],
  );

  const targetPaths = useMemo(
    () => (selectedPaths.length > 0 ? selectedPaths : activePath ? [activePath] : []),
    [selectedPaths, activePath],
  );

  // Accordion states (All expanded by default for immediate GeoSetter visibility!)
  const [openSections, setOpenSections] = useState<Record<string, boolean>>({
    geo: true,
    location: true,
    dates: false,
    editorial: true,
    camera: true,
    allTags: true,
  });

  const [openTagGroups, setOpenTagGroups] = useState<Record<string, boolean>>({
    GPS: true,
    Time: true,
    Camera: true,
    Image: true,
    IPTC: true,
    XMP: true,
    File: true,
  });

  // Form buffers synced to active photo
  const [latStr, setLatStr] = useState("");
  const [lonStr, setLonStr] = useState("");
  const [altStr, setAltStr] = useState("");
  const [headingStr, setHeadingStr] = useState("");
  const [headingRef, setHeadingRef] = useState<HeadingRef>("TrueNorth");
  const [destLatStr, setDestLatStr] = useState("");
  const [destLonStr, setDestLonStr] = useState("");

  const [sublocation, setSublocation] = useState("");
  const [city, setCity] = useState("");
  const [stateField, setStateField] = useState("");
  const [country, setCountry] = useState("");
  const [countryCode, setCountryCode] = useState("");

  const [tzOffset, setTzOffset] = useState("");
  const [shiftHours, setShiftHours] = useState("0");
  const [shiftMins, setShiftMins] = useState("0");
  const [shiftSecs, setShiftSecs] = useState("0");

  const [title, setTitle] = useState("");
  const [caption, setCaption] = useState("");
  const [keywordDraft, setKeywordDraft] = useState("");
  const [fkDraft, setFkDraft] = useState("");

  // Full EXIF/IPTC/XMP tag dump state (P1-9: separate disk fetch from dirty-patch overlay!)
  const [diskTags, setDiskTags] = useState<RawTagEntry[]>([]);
  const [tagFilter, setTagFilter] = useState("");
  const [loadingTags, setLoadingTags] = useState(false);

  useEffect(() => {
    if (!photo) return;
    setLatStr(photo.geo ? photo.geo.lat.toFixed(6) : "");
    setLonStr(photo.geo ? photo.geo.lon.toFixed(6) : "");
    setAltStr(photo.geo?.altitude_m != null ? photo.geo.altitude_m.toFixed(1) : "");
    setHeadingStr(photo.geo?.heading_deg != null ? photo.geo.heading_deg.toFixed(1) : "");
    setHeadingRef(photo.geo?.heading_ref ?? "TrueNorth");
    setDestLatStr(photo.geo?.dest_lat != null ? photo.geo.dest_lat.toFixed(6) : "");
    setDestLonStr(photo.geo?.dest_lon != null ? photo.geo.dest_lon.toFixed(6) : "");

    setSublocation(photo.location.sublocation ?? "");
    setCity(photo.location.city ?? "");
    setStateField(photo.location.state ?? "");
    setCountry(photo.location.country ?? "");
    setCountryCode(photo.location.country_code ?? "");

    setTzOffset(photo.tz_offset ?? "");
    setTitle(photo.editorial.title ?? "");
    setCaption(photo.editorial.caption ?? "");
  }, [photo]);

  // P1-9: Fetch complete EXIF/GPS/IPTC/XMP tag entries ONLY when basePhoto path/mtime changes (NEVER on keystrokes!)
  const basePhotoPath = basePhoto?.path ?? null;
  const basePhotoMtime = basePhoto?.mtime_ns ?? 0;

  useEffect(() => {
    let cancelled = false;
    if (!basePhotoPath) {
      setDiskTags([]);
      return;
    }
    setLoadingTags(true);
    void getPhotoAllTags(basePhotoPath, basePhoto ?? undefined)
      .then((entries) => {
        if (!cancelled) {
          setDiskTags(entries);
          setLoadingTags(false);
        }
      })
      .catch(() => {
        if (!cancelled) {
          setDiskTags(basePhoto ? buildAllTagsFromRecord(basePhoto) : []);
          setLoadingTags(false);
        }
      });
    return () => {
      cancelled = true;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [basePhotoPath, basePhotoMtime]);

  // Overlay unsaved edits live in memory without touching disk
  const rawTags = useMemo(() => {
    if (!photo) return [];
    if (!activePatch) return diskTags;
    const liveSummary = buildAllTagsFromRecord(photo);
    const merged = new Map<string, RawTagEntry>();
    for (const e of diskTags) {
      merged.set(`${e.group}::${e.tag}`, e);
    }
    for (const s of liveSummary) {
      merged.set(`${s.group}::${s.tag}`, s);
    }
    return Array.from(merged.values());
  }, [diskTags, photo, activePatch]);

  const groupedTags = useMemo(() => {
    const q = tagFilter.trim().toLowerCase();
    const map = new Map<string, RawTagEntry[]>();
    for (const g of TAG_GROUP_ORDER) map.set(g, []);

    for (const entry of rawTags) {
      if (
        q &&
        !entry.tag.toLowerCase().includes(q) &&
        !entry.value.toLowerCase().includes(q) &&
        !entry.group.toLowerCase().includes(q)
      ) {
        continue;
      }
      const bucket = map.get(entry.group) ?? [];
      bucket.push(entry);
      map.set(entry.group, bucket);
    }

    return Array.from(map.entries()).filter(([, list]) => list.length > 0);
  }, [rawTags, tagFilter]);

  const toggleSection = (key: string) =>
    setOpenSections((prev) => ({ ...prev, [key]: !prev[key] }));

  const toggleTagGroup = (group: string) =>
    setOpenTagGroups((prev) => ({ ...prev, [group]: !(prev[group] ?? true) }));

  if (!photo) {
    return (
      <aside
        aria-label="Metadata inspector"
        className="w-[348px] shrink-0 border-l flex items-center justify-center p-6 text-center"
        style={{
          backgroundColor: "var(--surface)",
          borderColor: "var(--border)",
          color: "var(--muted)",
        }}
      >
        <div className="space-y-1.5">
          <FileText className="w-7 h-7 mx-auto opacity-60" strokeWidth={1.5} aria-hidden="true" />
          <p className="text-xs font-medium" style={{ color: "var(--fg)" }}>
            No photo selected
          </p>
          <p className="text-[11px]">
            Select one or more photos to inspect all EXIF/IPTC/XMP tags and edit GPS coordinates.
          </p>
        </div>
      </aside>
    );
  }

  const isDirty = photo.path in dirtyPatches;
  const fovDeg = computeHorizontalFovDeg(photo.camera);

  const handleSmartCoordPaste = (e: React.ClipboardEvent<HTMLInputElement>) => {
    const pasted = e.clipboardData.getData("text");
    const parsed = parseSmartCoordinates(pasted);
    if (!parsed) return;
    e.preventDefault();
    setLatStr(parsed.lat.toFixed(6));
    setLonStr(parsed.lon.toFixed(6));
    patchPaths(targetPaths, {
      lat: { op: "set", value: parsed.lat },
      lon: { op: "set", value: parsed.lon },
    });
    pushToast(
      "success",
      `Smart-pasted coordinates to ${targetPaths.length} item(s)`,
      `${parsed.lat.toFixed(6)}, ${parsed.lon.toFixed(6)}`,
    );
  };

  const commitCoordBlur = () => {
    const lat = Number.parseFloat(latStr);
    const lon = Number.parseFloat(lonStr);
    if (latStr.trim() === "" && lonStr.trim() === "") return;
    if (Number.isNaN(lat) || Number.isNaN(lon) || lat < -90 || lat > 90 || lon < -180 || lon > 180) {
      pushToast("error", "Invalid Lat/Lon range", "Lat must be -90..90, Lon -180..180.");
      return;
    }
    if (
      photo.geo &&
      Math.abs(photo.geo.lat - lat) < 1e-7 &&
      Math.abs(photo.geo.lon - lon) < 1e-7
    ) {
      return;
    }
    patchPaths(targetPaths, {
      lat: { op: "set", value: Number(lat.toFixed(6)) },
      lon: { op: "set", value: Number(lon.toFixed(6)) },
    });
  };

  const commitOptionalNumber = (
    raw: string,
    field: "altitude_m" | "heading_deg" | "dest_lat" | "dest_lon",
    current: number | null | undefined,
  ) => {
    if (raw.trim() === "") {
      if (current != null) patchPaths(targetPaths, { [field]: { op: "clear" } });
      return;
    }
    const parsed = Number.parseFloat(raw);
    if (Number.isNaN(parsed)) return;
    if (current != null && Math.abs(current - parsed) < 1e-6) return;
    const val = field === "heading_deg" ? ((parsed % 360) + 360) % 360 : parsed;
    patchPaths(targetPaths, { [field]: { op: "set", value: val } });
  };

  const commitStringField = (
    value: string,
    field: "sublocation" | "city" | "state" | "country" | "country_code" | "title" | "caption" | "tz_offset",
    current: string | null,
  ) => {
    const trimmed = field === "country_code" ? value.trim().toUpperCase().slice(0, 3) : value.trim();
    if (trimmed === (current ?? "")) return;
    patchPaths(targetPaths, {
      [field]: trimmed === "" ? { op: "clear" } : { op: "set", value: trimmed },
    });
  };

  const handleApplyDateShift = () => {
    const h = Number.parseInt(shiftHours, 10) || 0;
    const m = Number.parseInt(shiftMins, 10) || 0;
    const s = Number.parseInt(shiftSecs, 10) || 0;
    const totalSecs = h * 3600 + m * 60 + s;
    if (totalSecs === 0) return;
    patchPaths(targetPaths, { date_shift_secs: totalSecs });
    setShiftHours("0");
    setShiftMins("0");
    setShiftSecs("0");
    pushToast("success", `Shifted timestamps by ${totalSecs > 0 ? "+" : ""}${totalSecs}s`);
  };

  const handleAddKeyword = (e: React.FormEvent) => {
    e.preventDefault();
    const kw = keywordDraft.trim();
    if (!kw) return;
    const next = Array.from(new Set([...photo.editorial.keywords, kw]));
    patchPaths(targetPaths, { keywords_replace: next });
    setKeywordDraft("");
  };

  const handleRemoveKeyword = (kw: string) => {
    const next = photo.editorial.keywords.filter((k) => k !== kw);
    patchPaths(targetPaths, { keywords_replace: next });
  };

  const handleAddForeignKey = (e: React.FormEvent) => {
    e.preventDefault();
    const fk = fkDraft.trim();
    if (!fk) return;
    const next = Array.from(new Set([...photo.editorial.foreign_keys, fk]));
    patchPaths(targetPaths, { foreign_keys_replace: next });
    setFkDraft("");
  };

  const handleRemoveForeignKey = (fk: string) => {
    const next = photo.editorial.foreign_keys.filter((k) => k !== fk);
    patchPaths(targetPaths, { foreign_keys_replace: next });
  };

  const fieldHighlightStyle = (modified: boolean, isGeoField = false): React.CSSProperties => ({
    backgroundColor: modified
      ? "var(--dirty-bg)"
      : isGeoField && photo.geo
        ? "var(--tagged-bg)"
        : "var(--bg)",
    borderColor: modified
      ? "var(--dirty)"
      : isGeoField && photo.geo
        ? "color-mix(in srgb, var(--tagged) 45%, var(--border))"
        : "var(--border)",
    color: "var(--fg)",
  });

  return (
    <aside
      aria-label="Metadata inspector and full EXIF viewer"
      className="w-[356px] shrink-0 border-l flex flex-col min-h-0 select-none"
      style={{
        backgroundColor: "var(--surface)",
        borderColor: "var(--border)",
      }}
    >
      {/* Inspector Header */}
      <div
        className="px-3 py-2 border-b flex items-center justify-between gap-2 shrink-0"
        style={{ borderColor: "var(--border)" }}
      >
        <div className="min-w-0">
          <div className="flex items-center gap-1.5">
            <span
              className="w-2.5 h-2.5 rounded-full shrink-0"
              style={{
                backgroundColor: isDirty
                  ? "var(--dirty)"
                  : photo.geo
                    ? "var(--tagged)"
                    : "transparent",
                border: !isDirty && !photo.geo ? "1.5px solid var(--muted)" : "none",
              }}
              aria-hidden="true"
            />
            <h2 className="text-xs font-semibold truncate" title={photo.file_name}>
              {targetPaths.length > 1 ? `${targetPaths.length} Photos Selected` : photo.file_name}
            </h2>
          </div>
          <div className="text-[10px] font-mono-num truncate" style={{ color: "var(--muted)" }}>
            {targetPaths.length > 1
              ? `Editing batch · Active: ${photo.file_name}`
              : `${photo.format.toUpperCase()} · ${formatFileSize(photo.file_size)}${photo.has_sidecar_xmp ? " · XMP Sidecar" : ""}`}
          </div>
        </div>

        <div className="flex items-center gap-1 shrink-0">
          <button
            type="button"
            onClick={copyActiveMetadata}
            aria-label="Copy metadata from active photo"
            title="Copy Geo & Location Metadata (Ctrl+C)"
            className="p-1.5 rounded border grs-transition hover:bg-[var(--hover)]"
            style={{
              backgroundColor: "var(--elevated)",
              borderColor: "var(--border)",
              color: "var(--fg)",
            }}
          >
            <ClipboardCopy className="w-3.5 h-3.5" strokeWidth={1.75} aria-hidden="true" />
          </button>
          <button
            type="button"
            onClick={pasteMetadataToSelected}
            aria-label="Paste copied metadata to selected photos"
            title="Paste Metadata (Ctrl+V)"
            className="p-1.5 rounded border grs-transition hover:bg-[var(--hover)]"
            style={{
              backgroundColor: "var(--elevated)",
              borderColor: "var(--border)",
              color: "var(--fg)",
            }}
          >
            <ClipboardPaste className="w-3.5 h-3.5" strokeWidth={1.75} aria-hidden="true" />
          </button>
          {isDirty && (
            <button
              type="button"
              onClick={() => revertPaths(targetPaths)}
              aria-label="Revert unsaved edits"
              title="Revert unsaved changes"
              className="p-1.5 rounded border grs-transition hover:bg-[var(--hover)]"
              style={{
                backgroundColor: "var(--dirty-bg)",
                borderColor: "var(--dirty)",
                color: "var(--dirty)",
              }}
            >
              <RotateCcw className="w-3.5 h-3.5" strokeWidth={1.75} aria-hidden="true" />
            </button>
          )}
        </div>
      </div>

      {/* Parse Warning Banner */}
      {photo.parse_warning && (
        <div
          role="alert"
          className="px-3 py-2 border-b flex items-start gap-2 text-[11px]"
          style={{
            backgroundColor: "var(--danger-bg)",
            borderColor: "var(--danger)",
            color: "var(--danger)",
          }}
        >
          <AlertTriangle className="w-3.5 h-3.5 mt-0.5 shrink-0" strokeWidth={2} aria-hidden="true" />
          <span>{photo.parse_warning}</span>
        </div>
      )}

      {/* Scrollable Inspector Body */}
      <div className="flex-1 overflow-y-auto divide-y" style={{ borderColor: "var(--border-subtle)" }}>
        {/* 1. GPS & Orientation */}
        <div>
          <SectionHeader
            icon={<MapPin className="w-3.5 h-3.5" strokeWidth={1.75} aria-hidden="true" />}
            title="GPS & Orientation"
            badge={photo.geo ? "Tagged" : "Missing"}
            accentColor={
              isFieldModified(activePatch, "lat") || isFieldModified(activePatch, "lon")
                ? "var(--dirty)"
                : photo.geo
                  ? "var(--tagged)"
                  : "var(--muted)"
            }
            open={openSections.geo}
            onToggle={() => toggleSection("geo")}
          />
          {openSections.geo && (
            <div className="p-3 space-y-2.5">
              <div className="grid grid-cols-2 gap-2">
                <label className="block">
                  <span className="block text-[10px] mb-0.5" style={{ color: "var(--muted)" }}>
                    Latitude (paste DMS / Maps URL)
                  </span>
                  <input
                    type="text"
                    value={latStr}
                    onChange={(e) => setLatStr(e.target.value)}
                    onPaste={handleSmartCoordPaste}
                    onBlur={commitCoordBlur}
                    placeholder="—"
                    className="w-full px-2 py-1 rounded text-xs font-mono-num border grs-transition"
                    style={fieldHighlightStyle(isFieldModified(activePatch, "lat"), true)}
                  />
                  {photo.geo && (
                    <span className="block text-[10px] font-mono-num mt-0.5" style={{ color: "var(--tagged)" }}>
                      {formatDms(photo.geo.lat, true)}
                    </span>
                  )}
                </label>

                <label className="block">
                  <span className="block text-[10px] mb-0.5" style={{ color: "var(--muted)" }}>
                    Longitude
                  </span>
                  <input
                    type="text"
                    value={lonStr}
                    onChange={(e) => setLonStr(e.target.value)}
                    onPaste={handleSmartCoordPaste}
                    onBlur={commitCoordBlur}
                    placeholder="—"
                    className="w-full px-2 py-1 rounded text-xs font-mono-num border grs-transition"
                    style={fieldHighlightStyle(isFieldModified(activePatch, "lon"), true)}
                  />
                  {photo.geo && (
                    <span className="block text-[10px] font-mono-num mt-0.5" style={{ color: "var(--tagged)" }}>
                      {formatDms(photo.geo.lon, false)}
                    </span>
                  )}
                </label>
              </div>

              <div className="grid grid-cols-3 gap-2">
                <label className="block">
                  <span className="block text-[10px] mb-0.5" style={{ color: "var(--muted)" }}>
                    Altitude (m)
                  </span>
                  <input
                    type="text"
                    value={altStr}
                    onChange={(e) => setAltStr(e.target.value)}
                    onBlur={() =>
                      commitOptionalNumber(altStr, "altitude_m", photo.geo?.altitude_m)
                    }
                    placeholder="—"
                    className="w-full px-2 py-1 rounded text-xs font-mono-num border grs-transition"
                    style={fieldHighlightStyle(isFieldModified(activePatch, "altitude_m"), true)}
                  />
                </label>

                <label className="block">
                  <span className="block text-[10px] mb-0.5" style={{ color: "var(--muted)" }}>
                    Azimuth (°)
                  </span>
                  <input
                    type="text"
                    value={headingStr}
                    onChange={(e) => setHeadingStr(e.target.value)}
                    onBlur={() =>
                      commitOptionalNumber(headingStr, "heading_deg", photo.geo?.heading_deg)
                    }
                    placeholder="0..360"
                    className="w-full px-2 py-1 rounded text-xs font-mono-num border grs-transition"
                    style={fieldHighlightStyle(isFieldModified(activePatch, "heading_deg"), true)}
                  />
                </label>

                <label className="block">
                  <span className="block text-[10px] mb-0.5" style={{ color: "var(--muted)" }}>
                    North Ref
                  </span>
                  <select
                    value={headingRef}
                    onChange={(e) => {
                      const next = e.target.value as HeadingRef;
                      setHeadingRef(next);
                      patchPaths(targetPaths, { heading_ref: { op: "set", value: next } });
                    }}
                    className="w-full px-1.5 py-1 rounded text-xs border"
                    style={{
                      backgroundColor: "var(--bg)",
                      borderColor: "var(--border)",
                      color: "var(--fg)",
                    }}
                  >
                    <option value="TrueNorth">True (T)</option>
                    <option value="MagneticNorth">Mag (M)</option>
                  </select>
                </label>
              </div>

              {/* Quick Compass Azimuth Chips */}
              <div className="flex items-center gap-1">
                <Compass className="w-3 h-3 shrink-0" style={{ color: "var(--muted)" }} aria-hidden="true" />
                {[
                  { label: "N", deg: 0 },
                  { label: "NE", deg: 45 },
                  { label: "E", deg: 90 },
                  { label: "SE", deg: 135 },
                  { label: "S", deg: 180 },
                  { label: "SW", deg: 225 },
                  { label: "W", deg: 270 },
                  { label: "NW", deg: 315 },
                ].map((c) => (
                  <button
                    key={c.label}
                    type="button"
                    disabled={!photo.geo}
                    onClick={() =>
                      patchPaths(targetPaths, {
                        heading_deg: { op: "set", value: c.deg },
                        heading_ref: { op: "set", value: headingRef },
                      })
                    }
                    className="flex-1 py-0.5 rounded text-[10px] font-mono-num border grs-transition hover:bg-[var(--hover)]"
                    style={{
                      backgroundColor: "var(--bg)",
                      borderColor: "var(--border-subtle)",
                      color: "var(--muted)",
                    }}
                  >
                    {c.label}
                  </button>
                ))}
              </div>

              {/* LookAt Destination Coordinates */}
              <div className="grid grid-cols-2 gap-2">
                <label className="block">
                  <span className="block text-[10px] mb-0.5" style={{ color: "var(--muted)" }}>
                    LookAt Dest Lat
                  </span>
                  <input
                    type="text"
                    value={destLatStr}
                    onChange={(e) => setDestLatStr(e.target.value)}
                    onBlur={() =>
                      commitOptionalNumber(destLatStr, "dest_lat", photo.geo?.dest_lat)
                    }
                    placeholder="—"
                    className="w-full px-2 py-1 rounded text-xs font-mono-num border"
                    style={fieldHighlightStyle(isFieldModified(activePatch, "dest_lat"))}
                  />
                </label>
                <label className="block">
                  <span className="block text-[10px] mb-0.5" style={{ color: "var(--muted)" }}>
                    LookAt Dest Lon
                  </span>
                  <input
                    type="text"
                    value={destLonStr}
                    onChange={(e) => setDestLonStr(e.target.value)}
                    onBlur={() =>
                      commitOptionalNumber(destLonStr, "dest_lon", photo.geo?.dest_lon)
                    }
                    placeholder="—"
                    className="w-full px-2 py-1 rounded text-xs font-mono-num border"
                    style={fieldHighlightStyle(isFieldModified(activePatch, "dest_lon"))}
                  />
                </label>
              </div>

              {/* Geo Actions: Reverse Geocode, SRTM Elevation, Copy GPS, Clear GPS (Privacy Strip) */}
              <div className="flex flex-wrap items-center gap-1.5 pt-0.5">
                <button
                  type="button"
                  disabled={!photo.geo}
                  onClick={() => void reverseGeocodeTarget(targetPaths)}
                  className="flex-1 inline-flex items-center justify-center gap-1.5 px-2.5 py-1.5 rounded text-xs font-medium grs-transition"
                  style={{
                    backgroundColor: "var(--primary)",
                    color: "var(--on-primary)",
                  }}
                >
                  <Globe className="w-3.5 h-3.5" strokeWidth={1.75} aria-hidden="true" />
                  <span>Reverse Geocode</span>
                </button>
                <button
                  type="button"
                  disabled={!photo.geo}
                  onClick={() => {
                    if (!photo.geo) return;
                    const text = `${photo.geo.lat.toFixed(6)}, ${photo.geo.lon.toFixed(6)}`;
                    void navigator.clipboard?.writeText(text).then(
                      () => pushToast("success", "Copied GPS coordinates", text),
                      () => pushToast("warning", "Clipboard unavailable", text),
                    );
                  }}
                  title="Copy GPS lat, lon to clipboard"
                  className="inline-flex items-center gap-1 px-2 py-1.5 rounded text-xs font-medium border grs-transition hover:bg-[var(--hover)]"
                  style={{
                    backgroundColor: "var(--elevated)",
                    borderColor: "var(--border)",
                    color: "var(--fg)",
                  }}
                >
                  <ClipboardCopy className="w-3.5 h-3.5" strokeWidth={1.75} aria-hidden="true" />
                  <span>Copy GPS</span>
                </button>
                <button
                  type="button"
                  disabled={!photo.geo}
                  onClick={() => void lookupElevationTarget(targetPaths)}
                  aria-label="Lookup SRTM elevation"
                  title="Lookup Offline SRTM Elevation"
                  className="p-1.5 rounded border grs-transition hover:bg-[var(--hover)]"
                  style={{
                    backgroundColor: "var(--elevated)",
                    borderColor: "var(--border)",
                    color: "var(--fg)",
                  }}
                >
                  <Mountain className="w-3.5 h-3.5" strokeWidth={1.75} aria-hidden="true" />
                </button>
                <button
                  type="button"
                  disabled={!photo.geo}
                  onClick={() => {
                    patchPaths(targetPaths, {
                      lat: { op: "clear" },
                      lon: { op: "clear" },
                      altitude_m: { op: "clear" },
                      heading_deg: { op: "clear" },
                      dest_lat: { op: "clear" },
                      dest_lon: { op: "clear" },
                    });
                    pushToast(
                      "info",
                      `Cleared GPS on ${targetPaths.length} item(s)`,
                      "Privacy strip queued — press Save (Ctrl+S) to write.",
                    );
                  }}
                  title="One-click privacy strip: clear all GPS coordinates"
                  className="inline-flex items-center gap-1 px-2 py-1.5 rounded text-xs font-medium border grs-transition hover:bg-[var(--danger-bg)]"
                  style={{
                    backgroundColor: "var(--elevated)",
                    borderColor: "var(--border)",
                    color: "var(--danger)",
                  }}
                >
                  <Trash2 className="w-3.5 h-3.5" strokeWidth={1.75} aria-hidden="true" />
                  <span>Clear GPS</span>
                </button>
                <button
                  type="button"
                  disabled={
                    !photo.geo &&
                    !photo.location.sublocation &&
                    !photo.location.city &&
                    !photo.location.state &&
                    !photo.location.country
                  }
                  onClick={() => {
                    patchPaths(targetPaths, {
                      lat: { op: "clear" },
                      lon: { op: "clear" },
                      altitude_m: { op: "clear" },
                      heading_deg: { op: "clear" },
                      heading_ref: { op: "clear" },
                      dest_lat: { op: "clear" },
                      dest_lon: { op: "clear" },
                      sublocation: { op: "clear" },
                      city: { op: "clear" },
                      state: { op: "clear" },
                      country: { op: "clear" },
                      country_code: { op: "clear" },
                    });
                    pushToast(
                      "warning",
                      `Privacy scrubbed all location on ${targetPaths.length} item(s)`,
                      "GPS + Altitude + Heading + IPTC/XMP City/State/Country cleared — press Save.",
                    );
                  }}
                  title="Privacy Scrub: remove GPS, altitude, heading, AND IPTC/XMP city/state/country in one click"
                  className="inline-flex items-center gap-1 px-2 py-1.5 rounded text-xs font-medium border grs-transition hover:bg-[var(--danger-bg)]"
                  style={{
                    backgroundColor: "var(--elevated)",
                    borderColor: "var(--border)",
                    color: "var(--danger)",
                  }}
                >
                  <ShieldOff className="w-3.5 h-3.5" strokeWidth={1.75} aria-hidden="true" />
                  <span>Scrub All</span>
                </button>
              </div>
            </div>
          )}
        </div>

        {/* 2. IPTC / XMP Location Hierarchy */}
        <div>
          <SectionHeader
            icon={<Globe className="w-3.5 h-3.5" strokeWidth={1.75} aria-hidden="true" />}
            title="IPTC / XMP Location"
            badge={photo.location.country_code ?? undefined}
            open={openSections.location}
            onToggle={() => toggleSection("location")}
          />
          {openSections.location && (
            <div className="p-3 space-y-2">
              <label className="block">
                <span className="block text-[10px] mb-0.5" style={{ color: "var(--muted)" }}>
                  Sublocation
                </span>
                <input
                  type="text"
                  value={sublocation}
                  onChange={(e) => setSublocation(e.target.value)}
                  onBlur={() =>
                    commitStringField(sublocation, "sublocation", photo.location.sublocation)
                  }
                  placeholder="Landmark, street, summit..."
                  className="w-full px-2 py-1 rounded text-xs border"
                  style={fieldHighlightStyle(isFieldModified(activePatch, "sublocation"))}
                />
              </label>

              <div className="grid grid-cols-2 gap-2">
                <label className="block">
                  <span className="block text-[10px] mb-0.5" style={{ color: "var(--muted)" }}>
                    City
                  </span>
                  <input
                    type="text"
                    value={city}
                    onChange={(e) => setCity(e.target.value)}
                    onBlur={() => commitStringField(city, "city", photo.location.city)}
                    className="w-full px-2 py-1 rounded text-xs border"
                    style={fieldHighlightStyle(isFieldModified(activePatch, "city"))}
                  />
                </label>

                <label className="block">
                  <span className="block text-[10px] mb-0.5" style={{ color: "var(--muted)" }}>
                    State / Province
                  </span>
                  <input
                    type="text"
                    value={stateField}
                    onChange={(e) => setStateField(e.target.value)}
                    onBlur={() => commitStringField(stateField, "state", photo.location.state)}
                    className="w-full px-2 py-1 rounded text-xs border"
                    style={fieldHighlightStyle(isFieldModified(activePatch, "state"))}
                  />
                </label>
              </div>

              <div className="grid grid-cols-[1fr_76px] gap-2">
                <label className="block">
                  <span className="block text-[10px] mb-0.5" style={{ color: "var(--muted)" }}>
                    Country
                  </span>
                  <input
                    type="text"
                    value={country}
                    onChange={(e) => setCountry(e.target.value)}
                    onBlur={() => commitStringField(country, "country", photo.location.country)}
                    className="w-full px-2 py-1 rounded text-xs border"
                    style={fieldHighlightStyle(isFieldModified(activePatch, "country"))}
                  />
                </label>

                <label className="block">
                  <span className="block text-[10px] mb-0.5" style={{ color: "var(--muted)" }}>
                    ISO Code
                  </span>
                  <input
                    type="text"
                    value={countryCode}
                    maxLength={3}
                    onChange={(e) => setCountryCode(e.target.value.toUpperCase())}
                    onBlur={() =>
                      commitStringField(countryCode, "country_code", photo.location.country_code)
                    }
                    placeholder="FR"
                    className="w-full px-2 py-1 rounded text-xs font-mono-num uppercase border"
                    style={fieldHighlightStyle(isFieldModified(activePatch, "country_code"))}
                  />
                </label>
              </div>
            </div>
          )}
        </div>

        {/* 3. Dates & Timezone Shift */}
        <div>
          <SectionHeader
            icon={<CalendarClock className="w-3.5 h-3.5" strokeWidth={1.75} aria-hidden="true" />}
            title="Date & Shift Tool"
            badge={photo.tz_offset ?? undefined}
            open={openSections.dates}
            onToggle={() => toggleSection("dates")}
          />
          {openSections.dates && (
            <div className="p-3 space-y-2">
              <div className="flex items-center justify-between text-xs">
                <span style={{ color: "var(--muted)" }}>DateTimeOriginal</span>
                <span
                  className="font-mono-num font-medium"
                  style={{
                    color: (activePatch?.date_shift_secs ?? 0) !== 0 ? "var(--dirty)" : "var(--fg)",
                  }}
                >
                  {formatTakenAt(photo.taken_at)}
                </span>
              </div>

              <label className="block">
                <span className="block text-[10px] mb-0.5" style={{ color: "var(--muted)" }}>
                  Timezone Offset (e.g. +02:00, -05:00)
                </span>
                <input
                  type="text"
                  value={tzOffset}
                  onChange={(e) => setTzOffset(e.target.value)}
                  onBlur={() => commitStringField(tzOffset, "tz_offset", photo.tz_offset)}
                  placeholder="+00:00"
                  className="w-full px-2 py-1 rounded text-xs font-mono-num border"
                  style={fieldHighlightStyle(isFieldModified(activePatch, "tz_offset"))}
                />
              </label>

              <div className="pt-1">
                <span className="block text-[10px] mb-1" style={{ color: "var(--muted)" }}>
                  Batch Shift Clock (± Hours / Mins / Secs)
                </span>
                <div className="grid grid-cols-4 gap-1.5">
                  <input
                    type="number"
                    value={shiftHours}
                    onChange={(e) => setShiftHours(e.target.value)}
                    aria-label="Shift hours"
                    placeholder="h"
                    className="px-1.5 py-1 rounded text-xs font-mono-num border"
                    style={{
                      backgroundColor: "var(--bg)",
                      borderColor: "var(--border)",
                      color: "var(--fg)",
                    }}
                  />
                  <input
                    type="number"
                    value={shiftMins}
                    onChange={(e) => setShiftMins(e.target.value)}
                    aria-label="Shift minutes"
                    placeholder="m"
                    className="px-1.5 py-1 rounded text-xs font-mono-num border"
                    style={{
                      backgroundColor: "var(--bg)",
                      borderColor: "var(--border)",
                      color: "var(--fg)",
                    }}
                  />
                  <input
                    type="number"
                    value={shiftSecs}
                    onChange={(e) => setShiftSecs(e.target.value)}
                    aria-label="Shift seconds"
                    placeholder="s"
                    className="px-1.5 py-1 rounded text-xs font-mono-num border"
                    style={{
                      backgroundColor: "var(--bg)",
                      borderColor: "var(--border)",
                      color: "var(--fg)",
                    }}
                  />
                  <button
                    type="button"
                    onClick={handleApplyDateShift}
                    className="px-2 py-1 rounded text-xs font-medium border grs-transition hover:bg-[var(--hover)]"
                    style={{
                      backgroundColor: "var(--elevated)",
                      borderColor: "var(--border)",
                      color: "var(--fg)",
                    }}
                  >
                    Shift
                  </button>
                </div>
              </div>
            </div>
          )}
        </div>

        {/* 4. Editorial & GeoSetter ForeignKeys */}
        <div>
          <SectionHeader
            icon={<Tag className="w-3.5 h-3.5" strokeWidth={1.75} aria-hidden="true" />}
            title="Editorial & ForeignKeys"
            badge={photo.editorial.keywords.length > 0 ? `${photo.editorial.keywords.length} kw` : undefined}
            open={openSections.editorial}
            onToggle={() => toggleSection("editorial")}
          />
          {openSections.editorial && (
            <div className="p-3 space-y-2.5">
              {/* Rating Stars */}
              <div className="flex items-center justify-between">
                <span className="text-[11px]" style={{ color: "var(--muted)" }}>
                  XMP Rating
                </span>
                <div className="flex items-center gap-0.5" role="group" aria-label="Set photo rating">
                  {[1, 2, 3, 4, 5].map((star) => {
                    const active = (photo.editorial.rating ?? 0) >= star;
                    return (
                      <button
                        key={star}
                        type="button"
                        onClick={() =>
                          patchPaths(targetPaths, {
                            rating:
                              photo.editorial.rating === star
                                ? { op: "clear" }
                                : { op: "set", value: star },
                          })
                        }
                        aria-label={`Set rating ${star} stars`}
                        className="p-0.5 rounded hover:bg-[var(--hover)]"
                        style={{ color: active ? "var(--dirty)" : "var(--muted)" }}
                      >
                        <Star
                          className="w-3.5 h-3.5"
                          fill={active ? "currentColor" : "none"}
                          strokeWidth={1.75}
                          aria-hidden="true"
                        />
                      </button>
                    );
                  })}
                </div>
              </div>

              <label className="block">
                <span className="block text-[10px] mb-0.5" style={{ color: "var(--muted)" }}>
                  Title (IPTC ObjectName / XMP-dc:Title)
                </span>
                <input
                  type="text"
                  value={title}
                  onChange={(e) => setTitle(e.target.value)}
                  onBlur={() => commitStringField(title, "title", photo.editorial.title)}
                  className="w-full px-2 py-1 rounded text-xs border"
                  style={fieldHighlightStyle(isFieldModified(activePatch, "title"))}
                />
              </label>

              <label className="block">
                <span className="block text-[10px] mb-0.5" style={{ color: "var(--muted)" }}>
                  Caption / Description
                </span>
                <textarea
                  rows={2}
                  value={caption}
                  onChange={(e) => setCaption(e.target.value)}
                  onBlur={() => commitStringField(caption, "caption", photo.editorial.caption)}
                  className="w-full px-2 py-1 rounded text-xs border resize-y"
                  style={fieldHighlightStyle(isFieldModified(activePatch, "caption"))}
                />
              </label>

              {/* Keywords Chips */}
              <div>
                <span className="block text-[10px] mb-1" style={{ color: "var(--muted)" }}>
                  Keywords (IPTC 2:25 / XMP-dc:Subject)
                </span>
                <div className="flex flex-wrap gap-1 mb-1.5">
                  {photo.editorial.keywords.map((kw) => (
                    <span
                      key={kw}
                      className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded text-[11px] border"
                      style={{
                        backgroundColor: "var(--elevated)",
                        borderColor: "var(--border)",
                        color: "var(--fg)",
                      }}
                    >
                      <span>{kw}</span>
                      <button
                        type="button"
                        onClick={() => handleRemoveKeyword(kw)}
                        aria-label={`Remove keyword ${kw}`}
                        className="hover:text-[var(--danger)]"
                      >
                        <X className="w-2.5 h-2.5" strokeWidth={2} aria-hidden="true" />
                      </button>
                    </span>
                  ))}
                </div>
                <form onSubmit={handleAddKeyword} className="flex gap-1">
                  <input
                    type="text"
                    value={keywordDraft}
                    onChange={(e) => setKeywordDraft(e.target.value)}
                    placeholder="Add keyword + Enter..."
                    aria-label="Add keyword"
                    className="flex-1 px-2 py-1 rounded text-xs border"
                    style={{
                      backgroundColor: "var(--bg)",
                      borderColor: "var(--border)",
                      color: "var(--fg)",
                    }}
                  />
                  <button
                    type="submit"
                    aria-label="Append keyword"
                    className="px-2 py-1 rounded border hover:bg-[var(--hover)]"
                    style={{
                      backgroundColor: "var(--elevated)",
                      borderColor: "var(--border)",
                      color: "var(--fg)",
                    }}
                  >
                    <Plus className="w-3.5 h-3.5" strokeWidth={2} aria-hidden="true" />
                  </button>
                </form>
              </div>

              {/* XMP-geosetter:ForeignKeys */}
              <div>
                <span className="block text-[10px] mb-1 font-mono-num" style={{ color: "var(--muted)" }}>
                  XMP-geosetter:ForeignKeys
                </span>
                <div className="flex flex-wrap gap-1 mb-1.5">
                  {photo.editorial.foreign_keys.map((fk) => (
                    <span
                      key={fk}
                      className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded text-[10px] font-mono-num border"
                      style={{
                        backgroundColor: "var(--primary-bg)",
                        borderColor: "var(--primary)",
                        color: "var(--primary-text)",
                      }}
                    >
                      <span>{fk}</span>
                      <button
                        type="button"
                        onClick={() => handleRemoveForeignKey(fk)}
                        aria-label={`Remove foreign key ${fk}`}
                      >
                        <X className="w-2.5 h-2.5" strokeWidth={2} aria-hidden="true" />
                      </button>
                    </span>
                  ))}
                </div>
                <form onSubmit={handleAddForeignKey} className="flex gap-1">
                  <input
                    type="text"
                    value={fkDraft}
                    onChange={(e) => setFkDraft(e.target.value)}
                    placeholder="Add ForeignKey ID..."
                    aria-label="Add GeoSetter ForeignKey"
                    className="flex-1 px-2 py-1 rounded text-xs font-mono-num border"
                    style={{
                      backgroundColor: "var(--bg)",
                      borderColor: "var(--border)",
                      color: "var(--fg)",
                    }}
                  />
                  <button
                    type="submit"
                    aria-label="Append foreign key"
                    className="px-2 py-1 rounded border hover:bg-[var(--hover)]"
                    style={{
                      backgroundColor: "var(--elevated)",
                      borderColor: "var(--border)",
                      color: "var(--fg)",
                    }}
                  >
                    <Plus className="w-3.5 h-3.5" strokeWidth={2} aria-hidden="true" />
                  </button>
                </form>
              </div>
            </div>
          )}
        </div>

        {/* 5. Camera EXIF Summary & Write Policy */}
        <div>
          <SectionHeader
            icon={<Camera className="w-3.5 h-3.5" strokeWidth={1.75} aria-hidden="true" />}
            title="Camera EXIF & Write Policy"
            open={openSections.camera}
            onToggle={() => toggleSection("camera")}
          />
          {openSections.camera && (
            <div className="p-3 space-y-2.5">
              <div
                className="rounded p-2 border space-y-1 text-[11px]"
                style={{ backgroundColor: "var(--bg)", borderColor: "var(--border-subtle)" }}
              >
                <div className="font-medium truncate">
                  {[photo.camera.make, photo.camera.model].filter(Boolean).join(" ") || "Unknown Camera"}
                </div>
                {photo.camera.lens && (
                  <div className="truncate" style={{ color: "var(--muted)" }}>
                    {photo.camera.lens}
                  </div>
                )}
                <div className="grid grid-cols-2 gap-x-2 gap-y-0.5 pt-1 font-mono-num text-[10px]">
                  <span style={{ color: "var(--muted)" }}>
                    Focal:{" "}
                    <strong style={{ color: "var(--fg)" }}>
                      {photo.camera.focal_length_mm != null ? `${photo.camera.focal_length_mm}mm` : "—"}
                      {photo.camera.focal_length_35mm != null
                        ? ` (${photo.camera.focal_length_35mm}eq)`
                        : ""}
                    </strong>
                  </span>
                  <span style={{ color: "var(--muted)" }}>
                    FOV:{" "}
                    <strong style={{ color: "var(--primary-text)" }}>
                      {fovDeg != null ? `${fovDeg.toFixed(1)}°` : "—"}
                    </strong>
                  </span>
                  <span style={{ color: "var(--muted)" }}>
                    Exp:{" "}
                    <strong style={{ color: "var(--fg)" }}>
                      {photo.camera.aperture != null ? `f/${photo.camera.aperture}` : "—"}{" "}
                      {photo.camera.shutter ? formatShutter(photo.camera.shutter) : ""}
                    </strong>
                  </span>
                  <span style={{ color: "var(--muted)" }}>
                    ISO:{" "}
                    <strong style={{ color: "var(--fg)" }}>{photo.camera.iso ?? "—"}</strong>
                  </span>
                </div>
              </div>

              {/* Write Policy Controls */}
              <div className="space-y-1.5">
                <div className="flex items-center gap-1.5 text-[10px] font-semibold uppercase tracking-wider" style={{ color: "var(--muted)" }}>
                  <HardDrive className="w-3 h-3" strokeWidth={1.75} aria-hidden="true" />
                  <span>Write Policy</span>
                </div>

                <div className="grid grid-cols-2 gap-1">
                  <button
                    type="button"
                    onClick={() => setWritePolicy({ raw_mode: "xmp_sidecar" })}
                    aria-pressed={writePolicy.raw_mode === "xmp_sidecar"}
                    className="px-2 py-1 rounded text-[11px] font-medium border grs-transition"
                    style={{
                      backgroundColor:
                        writePolicy.raw_mode === "xmp_sidecar" ? "var(--tagged-bg)" : "var(--bg)",
                      borderColor:
                        writePolicy.raw_mode === "xmp_sidecar" ? "var(--tagged)" : "var(--border)",
                      color:
                        writePolicy.raw_mode === "xmp_sidecar" ? "var(--tagged)" : "var(--muted)",
                    }}
                  >
                    RAW: XMP Sidecar
                  </button>
                  <button
                    type="button"
                    onClick={() => setWritePolicy({ raw_mode: "exif_tool_embedded" })}
                    aria-pressed={writePolicy.raw_mode === "exif_tool_embedded"}
                    className="px-2 py-1 rounded text-[11px] font-medium border grs-transition"
                    style={{
                      backgroundColor:
                        writePolicy.raw_mode === "exif_tool_embedded"
                          ? "var(--dirty-bg)"
                          : "var(--bg)",
                      borderColor:
                        writePolicy.raw_mode === "exif_tool_embedded"
                          ? "var(--dirty)"
                          : "var(--border)",
                      color:
                        writePolicy.raw_mode === "exif_tool_embedded"
                          ? "var(--dirty)"
                          : "var(--muted)",
                    }}
                  >
                    RAW: Embedded
                  </button>
                </div>

                <div className="flex items-center justify-between text-[11px] pt-0.5">
                  <label className="inline-flex items-center gap-1.5 cursor-pointer">
                    <input
                      type="checkbox"
                      checked={writePolicy.preserve_mtime}
                      onChange={(e) => setWritePolicy({ preserve_mtime: e.target.checked })}
                    />
                    <span>Preserve mtime</span>
                  </label>
                  <label className="inline-flex items-center gap-1.5 cursor-pointer">
                    <input
                      type="checkbox"
                      checked={writePolicy.write_dual_iptc_xmp}
                      onChange={(e) => setWritePolicy({ write_dual_iptc_xmp: e.target.checked })}
                    />
                    <span>Dual IPTC+XMP</span>
                  </label>
                </div>
              </div>
            </div>
          )}
        </div>

        {/* 6. Full Highlighted Metadata Panel (ALL EXIF / GPS / Time / Camera / IPTC / XMP) */}
        <div>
          <SectionHeader
            icon={<ListTree className="w-3.5 h-3.5" strokeWidth={1.75} aria-hidden="true" />}
            title="All EXIF / IPTC / XMP Tags"
            badge={`${rawTags.length}`}
            accentColor="var(--primary-text)"
            open={openSections.allTags}
            onToggle={() => toggleSection("allTags")}
          />
          {openSections.allTags && (
            <div className="p-2.5 space-y-2">
              <div className="relative">
                <Search
                  className="w-3.5 h-3.5 absolute left-2 top-1/2 -translate-y-1/2 pointer-events-none"
                  strokeWidth={1.75}
                  style={{ color: "var(--muted)" }}
                  aria-hidden="true"
                />
                <input
                  type="text"
                  value={tagFilter}
                  onChange={(e) => setTagFilter(e.target.value)}
                  placeholder="Filter EXIF / GPS / IPTC / XMP tags..."
                  aria-label="Filter metadata tags"
                  className="w-full pl-7 pr-6 py-1 rounded text-xs border"
                  style={{
                    backgroundColor: "var(--bg)",
                    borderColor: "var(--border)",
                    color: "var(--fg)",
                  }}
                />
                {tagFilter && (
                  <button
                    type="button"
                    onClick={() => setTagFilter("")}
                    aria-label="Clear tag filter"
                    className="absolute right-1.5 top-1/2 -translate-y-1/2 p-0.5"
                    style={{ color: "var(--muted)" }}
                  >
                    <X className="w-3 h-3" strokeWidth={2} aria-hidden="true" />
                  </button>
                )}
              </div>

              {loadingTags && rawTags.length === 0 ? (
                <div className="py-3 text-center text-[11px]" style={{ color: "var(--muted)" }}>
                  Reading full metadata headers...
                </div>
              ) : (
                <div className="space-y-1.5">
                  {groupedTags.map(([group, entries]) => {
                    const expanded = openTagGroups[group] ?? true;
                    const isGpsGroup = group === "GPS";
                    return (
                      <div
                        key={group}
                        className="rounded border overflow-hidden"
                        style={{
                          borderColor: isGpsGroup
                            ? "color-mix(in srgb, var(--tagged) 45%, var(--border))"
                            : "var(--border-subtle)",
                          backgroundColor: "var(--bg)",
                        }}
                      >
                        <button
                          type="button"
                          onClick={() => toggleTagGroup(group)}
                          aria-expanded={expanded}
                          className="w-full flex items-center justify-between px-2 py-1 text-[10px] font-semibold uppercase tracking-wider grs-transition hover:bg-[var(--hover)]"
                          style={{
                            backgroundColor: isGpsGroup ? "var(--tagged-bg)" : "var(--elevated)",
                            color: isGpsGroup ? "var(--tagged)" : "var(--muted)",
                          }}
                        >
                          <span>
                            {group} ({entries.length})
                          </span>
                          {expanded ? (
                            <ChevronDown className="w-3 h-3" aria-hidden="true" />
                          ) : (
                            <ChevronRight className="w-3 h-3" aria-hidden="true" />
                          )}
                        </button>

                        {expanded && (
                          <div className="divide-y" style={{ borderColor: "var(--border-subtle)" }}>
                            {entries.map((entry, idx) => {
                              const dirtyRow = isTagDirty(entry, activePatch);
                              const warningRow = entry.tag.toLowerCase().includes("warning");
                              const gpsRow = group === "GPS";

                              return (
                                <div
                                  key={`${entry.group}-${entry.tag}-${idx}`}
                                  className="grid grid-cols-[118px_1fr] gap-2 px-2 py-1 text-[11px] items-start"
                                  style={{
                                    backgroundColor: warningRow
                                      ? "var(--danger-bg)"
                                      : dirtyRow
                                        ? "var(--dirty-bg)"
                                        : gpsRow
                                          ? "color-mix(in srgb, var(--tagged) 7%, transparent)"
                                          : "transparent",
                                    borderLeft: warningRow
                                      ? "2px solid var(--danger)"
                                      : dirtyRow
                                        ? "2px solid var(--dirty)"
                                        : gpsRow
                                          ? "2px solid var(--tagged)"
                                          : "2px solid transparent",
                                  }}
                                >
                                  <span
                                    className="truncate font-medium"
                                    title={entry.tag}
                                    style={{
                                      color: warningRow
                                        ? "var(--danger)"
                                        : dirtyRow
                                          ? "var(--dirty)"
                                          : gpsRow
                                            ? "var(--tagged)"
                                            : "var(--muted)",
                                    }}
                                  >
                                    {entry.tag}
                                  </span>
                                  <span
                                    className="font-mono-num break-words min-w-0"
                                    style={{
                                      overflowWrap: "anywhere",
                                      color: warningRow ? "var(--danger)" : "var(--fg)",
                                    }}
                                  >
                                    {entry.value}
                                  </span>
                                </div>
                              );
                            })}
                          </div>
                        )}
                      </div>
                    );
                  })}
                </div>
              )}
            </div>
          )}
        </div>
      </div>
    </aside>
  );
};
