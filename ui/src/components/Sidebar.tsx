import React, { useMemo, useState } from "react";
import {
  Bookmark,
  Eye,
  EyeOff,
  FileCode2,
  Filter,
  Folder,
  MapPin,
  Plus,
  Radar,
  Route,
  Search,
  Star,
  Trash2,
  X,
} from "lucide-react";
import { formatCoordPair } from "../lib/format";
import { getEffectivePhotos, useAppStore } from "../store/useAppStore";
import { isRawFormat, type PhotoFormat } from "../types/models";

const FORMAT_OPTIONS: Array<{ value: PhotoFormat | "all"; label: string }> = [
  { value: "all", label: "All Formats" },
  { value: "jpeg", label: "JPEG" },
  { value: "png", label: "PNG (Lossless)" },
  { value: "mp4", label: "MP4 Video" },
  { value: "mov", label: "MOV Video" },
  { value: "arw", label: "Sony ARW" },
  { value: "cr3", label: "Canon CR3" },
  { value: "cr2", label: "Canon CR2" },
  { value: "nef", label: "Nikon NEF" },
  { value: "raf", label: "Fujifilm RAF" },
  { value: "dng", label: "Adobe DNG" },
  { value: "orf", label: "Olympus ORF" },
  { value: "rw2", label: "Panasonic RW2" },
  { value: "tiff", label: "TIFF" },
  { value: "heic", label: "HEIC" },
];

const RADIUS_OPTIONS: Array<{ value: number | null; label: string }> = [
  { value: null, label: "Off" },
  { value: 1, label: "1 km" },
  { value: 5, label: "5 km" },
  { value: 25, label: "25 km" },
  { value: 100, label: "100 km" },
];

export const Sidebar: React.FC = () => {
  const folderPath = useAppStore((s) => s.folderPath);
  const recursive = useAppStore((s) => s.recursive);
  const photos = useAppStore((s) => s.photos);
  const dirtyPatches = useAppStore((s) => s.dirtyPatches);
  const activePath = useAppStore((s) => s.activePath);
  const selectedPaths = useAppStore((s) => s.selectedPaths);

  const searchText = useAppStore((s) => s.searchText);
  const setSearchText = useAppStore((s) => s.setSearchText);
  const formatFilter = useAppStore((s) => s.formatFilter);
  const setFormatFilter = useAppStore((s) => s.setFormatFilter);
  const minRating = useAppStore((s) => s.minRating);
  const setMinRating = useAppStore((s) => s.setMinRating);
  const nearbyRadiusKm = useAppStore((s) => s.nearbyRadiusKm);
  const setNearbyRadiusKm = useAppStore((s) => s.setNearbyRadiusKm);
  const mediaQuickFilter = useAppStore((s) => s.mediaQuickFilter);
  const setMediaQuickFilter = useAppStore((s) => s.setMediaQuickFilter);
  const gpsFilter = useAppStore((s) => s.gpsFilter);
  const rawOnly = useAppStore((s) => s.rawOnly);
  const clearAllFilters = useAppStore((s) => s.clearAllFilters);

  const favorites = useAppStore((s) => s.favorites);
  const addFavoriteFromActive = useAppStore((s) => s.addFavoriteFromActive);
  const applyFavoriteToSelected = useAppStore((s) => s.applyFavoriteToSelected);
  const removeFavorite = useAppStore((s) => s.removeFavorite);
  const requestMapFocus = useAppStore((s) => s.requestMapFocus);

  const templates = useAppStore((s) => s.templates);
  const addTemplateFromActive = useAppStore((s) => s.addTemplateFromActive);
  const applyTemplateToSelected = useAppStore((s) => s.applyTemplateToSelected);
  const removeTemplate = useAppStore((s) => s.removeTemplate);

  const tracks = useAppStore((s) => s.tracks);
  const hiddenTrackIds = useAppStore((s) => s.hiddenTrackIds);
  const toggleTrackVisibility = useAppStore((s) => s.toggleTrackVisibility);
  const removeTrack = useAppStore((s) => s.removeTrack);
  const pickAndLoadTracks = useAppStore((s) => s.pickAndLoadTracks);

  const [newFavName, setNewFavName] = useState("");
  const [addingFav, setAddingFav] = useState(false);
  const [newTplName, setNewTplName] = useState("");
  const [addingTpl, setAddingTpl] = useState(false);

  const effective = useMemo(
    () => getEffectivePhotos(photos, dirtyPatches),
    [photos, dirtyPatches],
  );
  const { totalCount, taggedCount, rawCount, dirtyCount, taggedPct } = useMemo(() => {
    let tagged = 0;
    let raw = 0;
    for (const p of effective) {
      if (p.geo != null) tagged++;
      if (isRawFormat(p.format)) raw++;
    }
    const total = effective.length;
    return {
      totalCount: total,
      taggedCount: tagged,
      rawCount: raw,
      dirtyCount: Object.keys(dirtyPatches).length,
      taggedPct: total > 0 ? Math.round((tagged / total) * 100) : 0,
    };
  }, [effective, dirtyPatches]);

  const activePhoto = useMemo(
    () => (activePath ? effective.find((p) => p.path === activePath) ?? null : null),
    [activePath, effective],
  );
  const hasActiveFilters =
    gpsFilter !== "all" ||
    mediaQuickFilter !== "all" ||
    rawOnly ||
    formatFilter !== "all" ||
    minRating > 0 ||
    searchText.trim().length > 0 ||
    nearbyRadiusKm !== null;

  const folderShortName = folderPath
    ? folderPath.split(/[\\/]/).filter(Boolean).pop() ?? folderPath
    : "No folder loaded";

  const handleSaveFav = async (e: React.FormEvent) => {
    e.preventDefault();
    await addFavoriteFromActive(newFavName);
    setNewFavName("");
    setAddingFav(false);
  };

  const handleSaveTpl = async (e: React.FormEvent) => {
    e.preventDefault();
    await addTemplateFromActive(newTplName);
    setNewTplName("");
    setAddingTpl(false);
  };

  return (
    <aside
      aria-label="Catalog filters, favorites, templates and tracks"
      className="w-[248px] shrink-0 border-r flex flex-col overflow-y-auto select-none"
      style={{
        backgroundColor: "var(--surface)",
        borderColor: "var(--border)",
      }}
    >
      {/* Folder Summary */}
      <section className="p-3 border-b" style={{ borderColor: "var(--border-subtle)" }}>
        <div className="flex items-center justify-between gap-2 mb-1.5">
          <div className="flex items-center gap-1.5 min-w-0">
            <Folder
              className="w-3.5 h-3.5 shrink-0"
              strokeWidth={1.75}
              style={{ color: "var(--primary-text)" }}
              aria-hidden="true"
            />
            <h2 className="text-xs font-semibold truncate" title={folderPath}>
              {folderShortName}
            </h2>
          </div>
          {recursive && (
            <span
              className="text-[10px] font-mono-num px-1.5 py-0.5 rounded"
              style={{ backgroundColor: "var(--primary-bg)", color: "var(--primary-text)" }}
            >
              FLAT
            </span>
          )}
        </div>

        <div className="grid grid-cols-3 gap-1.5 text-center my-2">
          <div
            className="rounded px-1.5 py-1 border"
            style={{ backgroundColor: "var(--bg)", borderColor: "var(--border-subtle)" }}
          >
            <div className="font-mono-num text-xs font-semibold">{totalCount}</div>
            <div className="text-[10px]" style={{ color: "var(--muted)" }}>
              Photos
            </div>
          </div>
          <div
            className="rounded px-1.5 py-1 border"
            style={{ backgroundColor: "var(--bg)", borderColor: "var(--border-subtle)" }}
          >
            <div
              className="font-mono-num text-xs font-semibold"
              style={{ color: "var(--tagged)" }}
            >
              {taggedCount}
            </div>
            <div className="text-[10px]" style={{ color: "var(--muted)" }}>
              Tagged
            </div>
          </div>
          <div
            className="rounded px-1.5 py-1 border"
            style={{ backgroundColor: "var(--bg)", borderColor: "var(--border-subtle)" }}
          >
            <div
              className="font-mono-num text-xs font-semibold"
              style={{ color: dirtyCount > 0 ? "var(--dirty)" : "var(--fg)" }}
            >
              {dirtyCount > 0 ? dirtyCount : rawCount}
            </div>
            <div className="text-[10px]" style={{ color: "var(--muted)" }}>
              {dirtyCount > 0 ? "Unsaved" : "RAW"}
            </div>
          </div>
        </div>

        {/* Geotagged Coverage Bar */}
        <div className="flex items-center justify-between text-[11px] mb-1">
          <span style={{ color: "var(--muted)" }}>GPS Coverage</span>
          <span className="font-mono-num font-medium">{taggedPct}%</span>
        </div>
        <div
          className="w-full h-1.5 rounded-full overflow-hidden"
          style={{ backgroundColor: "var(--elevated)" }}
        >
          <div
            className="h-full rounded-full grs-transition"
            style={{
              width: `${taggedPct}%`,
              backgroundColor: "var(--tagged)",
            }}
          />
        </div>
      </section>

      {/* Facet Filters */}
      <section className="p-3 border-b space-y-2.5" style={{ borderColor: "var(--border-subtle)" }}>
        <div className="flex items-center justify-between">
          <div className="flex items-center gap-1.5">
            <Filter className="w-3.5 h-3.5" strokeWidth={1.75} style={{ color: "var(--muted)" }} aria-hidden="true" />
            <h2 className="text-[11px] font-semibold uppercase tracking-wider" style={{ color: "var(--muted)" }}>
              Facet Filters
            </h2>
          </div>
          {hasActiveFilters && (
            <button
              type="button"
              onClick={clearAllFilters}
              className="text-[11px] grs-transition hover:underline"
              style={{ color: "var(--primary-text)" }}
            >
              Reset
            </button>
          )}
        </div>

        {/* Text search */}
        <div className="relative">
          <Search
            className="w-3.5 h-3.5 absolute left-2 top-1/2 -translate-y-1/2 pointer-events-none"
            strokeWidth={1.75}
            style={{ color: "var(--muted)" }}
            aria-hidden="true"
          />
          <input
            type="text"
            value={searchText}
            onChange={(e) => setSearchText(e.target.value)}
            placeholder="File, city, lens, tag..."
            aria-label="Search photos by filename, location, camera, or keyword"
            className="w-full pl-7 pr-6 py-1 rounded text-xs border grs-transition"
            style={{
              backgroundColor: "var(--bg)",
              borderColor: "var(--border)",
              color: "var(--fg)",
            }}
          />
          {searchText && (
            <button
              type="button"
              onClick={() => setSearchText("")}
              aria-label="Clear search query"
              className="absolute right-1.5 top-1/2 -translate-y-1/2 p-0.5 rounded hover:bg-[var(--hover)]"
              style={{ color: "var(--muted)" }}
            >
              <X className="w-3 h-3" strokeWidth={1.75} aria-hidden="true" />
            </button>
          )}
        </div>

        {/* Quick Media Type Pills (JPEG / PNG / MP4 / RAW) */}
        <div className="grid grid-cols-4 gap-1" role="group" aria-label="Quick media type filter">
          {(["jpeg", "png", "mp4", "raw"] as const).map((kind) => {
            const active = mediaQuickFilter === kind;
            return (
              <button
                key={kind}
                type="button"
                onClick={() => setMediaQuickFilter(active ? "all" : kind)}
                aria-pressed={active}
                className="px-1.5 py-1 rounded text-[10px] font-mono-num uppercase border grs-transition"
                style={{
                  backgroundColor: active ? "var(--primary-bg)" : "var(--bg)",
                  borderColor: active ? "var(--primary)" : "var(--border-subtle)",
                  color: active ? "var(--primary-text)" : "var(--muted)",
                }}
              >
                {kind}
              </button>
            );
          })}
        </div>

        {/* Format select */}
        <label className="block">
          <span className="block text-[11px] mb-1" style={{ color: "var(--muted)" }}>
            Container Format
          </span>
          <select
            value={formatFilter}
            onChange={(e) => setFormatFilter(e.target.value as PhotoFormat | "all")}
            className="w-full px-2 py-1 rounded text-xs border grs-transition"
            style={{
              backgroundColor: "var(--bg)",
              borderColor: "var(--border)",
              color: "var(--fg)",
            }}
          >
            {FORMAT_OPTIONS.map((opt) => (
              <option key={opt.value} value={opt.value}>
                {opt.label}
              </option>
            ))}
          </select>
        </label>

        {/* Min Rating */}
        <div>
          <div className="flex items-center justify-between text-[11px] mb-1">
            <span style={{ color: "var(--muted)" }}>Min Rating</span>
            <span className="font-mono-num" style={{ color: "var(--muted)" }}>
              {minRating > 0 ? `${minRating}+` : "Any"}
            </span>
          </div>
          <div className="flex items-center gap-1" role="group" aria-label="Minimum rating filter">
            {[1, 2, 3, 4, 5].map((star) => {
              const active = star <= minRating;
              return (
                <button
                  key={star}
                  type="button"
                  onClick={() => setMinRating(minRating === star ? 0 : star)}
                  aria-label={`Filter minimum ${star} stars`}
                  aria-pressed={active}
                  className="p-1 rounded grs-transition hover:bg-[var(--hover)]"
                  style={{ color: active ? "var(--dirty)" : "var(--muted)" }}
                >
                  <Star
                    className="w-3.5 h-3.5"
                    strokeWidth={1.75}
                    fill={active ? "currentColor" : "none"}
                    aria-hidden="true"
                  />
                </button>
              );
            })}
          </div>
        </div>

        {/* Nearby Radius */}
        <div>
          <div className="flex items-center gap-1 text-[11px] mb-1" style={{ color: "var(--muted)" }}>
            <Radar className="w-3 h-3" strokeWidth={1.75} aria-hidden="true" />
            <span>Nearby Active Photo</span>
          </div>
          <div className="grid grid-cols-5 gap-1">
            {RADIUS_OPTIONS.map((opt) => {
              const active = nearbyRadiusKm === opt.value;
              const disabled = opt.value !== null && !activePhoto?.geo;
              return (
                <button
                  key={String(opt.value)}
                  type="button"
                  disabled={disabled}
                  onClick={() => setNearbyRadiusKm(opt.value)}
                  aria-pressed={active}
                  title={
                    disabled
                      ? "Select a geotagged photo to filter by nearby radius"
                      : `Filter within ${opt.label}`
                  }
                  className="px-1 py-1 rounded text-[10px] font-mono-num border grs-transition"
                  style={{
                    backgroundColor: active ? "var(--primary-bg)" : "var(--bg)",
                    borderColor: active ? "var(--primary)" : "var(--border-subtle)",
                    color: active ? "var(--primary-text)" : "var(--muted)",
                  }}
                >
                  {opt.label}
                </button>
              );
            })}
          </div>
        </div>
      </section>

      {/* Saved Map Favorites */}
      <section className="p-3 border-b space-y-2" style={{ borderColor: "var(--border-subtle)" }}>
        <div className="flex items-center justify-between">
          <div className="flex items-center gap-1.5">
            <Bookmark className="w-3.5 h-3.5" strokeWidth={1.75} style={{ color: "var(--muted)" }} aria-hidden="true" />
            <h2 className="text-[11px] font-semibold uppercase tracking-wider" style={{ color: "var(--muted)" }}>
              Map Favorites
            </h2>
          </div>
          <button
            type="button"
            onClick={() => setAddingFav((v) => !v)}
            aria-label="Add current photo location as favorite"
            title="Save active photo coordinates as favorite"
            className="p-1 rounded grs-transition hover:bg-[var(--hover)]"
            style={{ color: "var(--primary-text)" }}
          >
            <Plus className="w-3.5 h-3.5" strokeWidth={2} aria-hidden="true" />
          </button>
        </div>

        {addingFav && (
          <form onSubmit={(e) => void handleSaveFav(e)} className="flex items-center gap-1">
            <input
              type="text"
              value={newFavName}
              onChange={(e) => setNewFavName(e.target.value)}
              placeholder="Favorite name..."
              aria-label="New favorite name"
              className="flex-1 min-w-0 px-2 py-1 rounded text-xs border"
              style={{
                backgroundColor: "var(--bg)",
                borderColor: "var(--border)",
                color: "var(--fg)",
              }}
            />
            <button
              type="submit"
              className="px-2 py-1 rounded text-xs font-medium"
              style={{ backgroundColor: "var(--primary)", color: "var(--on-primary)" }}
            >
              Add
            </button>
          </form>
        )}

        <div className="space-y-1">
          {favorites.map((fav) => (
            <div
              key={fav.id}
              className="group flex items-center justify-between gap-1 px-2 py-1.5 rounded border grs-transition hover:bg-[var(--hover)]"
              style={{
                backgroundColor: "var(--bg)",
                borderColor: "var(--border-subtle)",
              }}
            >
              <button
                type="button"
                onClick={() => requestMapFocus(fav.lat, fav.lon, 13)}
                className="flex-1 min-w-0 text-left"
                title={`Center map on ${fav.name} (${formatCoordPair(fav.lat, fav.lon, 4)})`}
              >
                <div className="text-xs font-medium truncate">{fav.name}</div>
                <div
                  className="text-[10px] font-mono-num truncate"
                  style={{ color: "var(--muted)" }}
                >
                  {formatCoordPair(fav.lat, fav.lon, 4)}
                </div>
              </button>

              <div className="flex items-center gap-0.5 shrink-0">
                <button
                  type="button"
                  onClick={() => applyFavoriteToSelected(fav)}
                  disabled={selectedPaths.length === 0}
                  aria-label={`Apply favorite ${fav.name} to selected photos`}
                  title={`Assign to ${selectedPaths.length} selected photo(s)`}
                  className="p-1 rounded grs-transition hover:bg-[var(--elevated)]"
                  style={{ color: "var(--tagged)" }}
                >
                  <MapPin className="w-3.5 h-3.5" strokeWidth={1.75} aria-hidden="true" />
                </button>
                <button
                  type="button"
                  onClick={() => void removeFavorite(fav.id)}
                  aria-label={`Delete favorite ${fav.name}`}
                  title="Remove favorite"
                  className="p-1 rounded opacity-0 group-hover:opacity-100 focus:opacity-100 grs-transition hover:bg-[var(--elevated)]"
                  style={{ color: "var(--danger)" }}
                >
                  <Trash2 className="w-3 h-3" strokeWidth={1.75} aria-hidden="true" />
                </button>
              </div>
            </div>
          ))}
          {favorites.length === 0 && (
            <p className="text-[11px] py-1" style={{ color: "var(--muted)" }}>
              No saved map favorites yet.
            </p>
          )}
        </div>
      </section>

      {/* Metadata Templates */}
      <section className="p-3 border-b space-y-2" style={{ borderColor: "var(--border-subtle)" }}>
        <div className="flex items-center justify-between">
          <div className="flex items-center gap-1.5">
            <FileCode2 className="w-3.5 h-3.5" strokeWidth={1.75} style={{ color: "var(--muted)" }} aria-hidden="true" />
            <h2 className="text-[11px] font-semibold uppercase tracking-wider" style={{ color: "var(--muted)" }}>
              Templates
            </h2>
          </div>
          <button
            type="button"
            onClick={() => setAddingTpl((v) => !v)}
            aria-label="Save active photo metadata as template"
            title="Save active metadata as reusable template"
            className="p-1 rounded grs-transition hover:bg-[var(--hover)]"
            style={{ color: "var(--primary-text)" }}
          >
            <Plus className="w-3.5 h-3.5" strokeWidth={2} aria-hidden="true" />
          </button>
        </div>

        {addingTpl && (
          <form onSubmit={(e) => void handleSaveTpl(e)} className="flex items-center gap-1">
            <input
              type="text"
              value={newTplName}
              onChange={(e) => setNewTplName(e.target.value)}
              placeholder="Template name..."
              aria-label="New template name"
              className="flex-1 min-w-0 px-2 py-1 rounded text-xs border"
              style={{
                backgroundColor: "var(--bg)",
                borderColor: "var(--border)",
                color: "var(--fg)",
              }}
            />
            <button
              type="submit"
              className="px-2 py-1 rounded text-xs font-medium"
              style={{ backgroundColor: "var(--primary)", color: "var(--on-primary)" }}
            >
              Save
            </button>
          </form>
        )}

        <div className="space-y-1">
          {templates.map((tpl) => (
            <div
              key={tpl.id}
              className="group flex items-center justify-between gap-1 px-2 py-1.5 rounded border grs-transition hover:bg-[var(--hover)]"
              style={{
                backgroundColor: "var(--bg)",
                borderColor: "var(--border-subtle)",
              }}
            >
              <button
                type="button"
                onClick={() => applyTemplateToSelected(tpl)}
                disabled={selectedPaths.length === 0}
                className="flex-1 min-w-0 text-left text-xs font-medium truncate"
                title={`Apply template "${tpl.name}" to ${selectedPaths.length} selected photo(s)`}
              >
                {tpl.name}
              </button>
              <button
                type="button"
                onClick={() => void removeTemplate(tpl.id)}
                aria-label={`Delete template ${tpl.name}`}
                className="p-1 rounded opacity-0 group-hover:opacity-100 focus:opacity-100 grs-transition hover:bg-[var(--elevated)]"
                style={{ color: "var(--danger)" }}
              >
                <Trash2 className="w-3 h-3" strokeWidth={1.75} aria-hidden="true" />
              </button>
            </div>
          ))}
        </div>
      </section>

      {/* Loaded GPX Tracks */}
      <section className="p-3 space-y-2">
        <div className="flex items-center justify-between">
          <div className="flex items-center gap-1.5">
            <Route className="w-3.5 h-3.5" strokeWidth={1.75} style={{ color: "var(--muted)" }} aria-hidden="true" />
            <h2 className="text-[11px] font-semibold uppercase tracking-wider" style={{ color: "var(--muted)" }}>
              GPS Tracks ({tracks.length})
            </h2>
          </div>
          <button
            type="button"
            onClick={() => void pickAndLoadTracks()}
            aria-label="Load GPS track file"
            title="Load GPX / KML / FIT / NMEA track"
            className="p-1 rounded grs-transition hover:bg-[var(--hover)]"
            style={{ color: "var(--primary-text)" }}
          >
            <Plus className="w-3.5 h-3.5" strokeWidth={2} aria-hidden="true" />
          </button>
        </div>

        <div className="space-y-1">
          {tracks.map((track) => {
            const hidden = !!hiddenTrackIds[track.id];
            const firstPt = track.segments[0]?.points[0];
            return (
              <div
                key={track.id}
                className="group flex items-center gap-1.5 px-2 py-1.5 rounded border grs-transition hover:bg-[var(--hover)]"
                style={{
                  backgroundColor: "var(--bg)",
                  borderColor: "var(--border-subtle)",
                  opacity: hidden ? 0.55 : 1,
                }}
              >
                <span
                  className="w-2 h-2 rounded-full shrink-0"
                  style={{ backgroundColor: track.color }}
                  aria-hidden="true"
                />
                <button
                  type="button"
                  onClick={() => {
                    if (firstPt) requestMapFocus(firstPt.lat, firstPt.lon, 12);
                  }}
                  className="flex-1 min-w-0 text-left"
                  title={`Focus map on ${track.name}`}
                >
                  <div className="text-xs font-medium truncate">{track.name}</div>
                  <div className="text-[10px] font-mono-num" style={{ color: "var(--muted)" }}>
                    {track.point_count.toLocaleString()} pts
                  </div>
                </button>
                <button
                  type="button"
                  onClick={() => toggleTrackVisibility(track.id)}
                  aria-label={hidden ? `Show track ${track.name}` : `Hide track ${track.name}`}
                  className="p-1 rounded grs-transition hover:bg-[var(--elevated)]"
                  style={{ color: "var(--muted)" }}
                >
                  {hidden ? (
                    <EyeOff className="w-3.5 h-3.5" strokeWidth={1.75} aria-hidden="true" />
                  ) : (
                    <Eye className="w-3.5 h-3.5" strokeWidth={1.75} aria-hidden="true" />
                  )}
                </button>
                <button
                  type="button"
                  onClick={() => removeTrack(track.id)}
                  aria-label={`Remove track ${track.name}`}
                  className="p-1 rounded opacity-0 group-hover:opacity-100 focus:opacity-100 grs-transition hover:bg-[var(--elevated)]"
                  style={{ color: "var(--danger)" }}
                >
                  <Trash2 className="w-3 h-3" strokeWidth={1.75} aria-hidden="true" />
                </button>
              </div>
            );
          })}
          {tracks.length === 0 && (
            <p className="text-[11px] py-1" style={{ color: "var(--muted)" }}>
              No GPX/KML/FIT tracks loaded.
            </p>
          )}
        </div>
      </section>
    </aside>
  );
};
