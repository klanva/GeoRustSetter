import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import {
  AlertTriangle,
  ArrowDown,
  ArrowUp,
  Compass,
  Film,
  FolderOpen,
  Image as ImageIcon,
  Maximize2,
  Star,
} from "lucide-react";
import {
  formatAltitude,
  formatCoordPair,
  formatExposureShort,
  formatFileSize,
  formatHeading,
  formatTakenAt,
} from "../lib/format";
import { thumbUrl } from "../lib/tauriApi";
import { getFilteredSortedPhotos, useAppStore } from "../store/useAppStore";
import { isRawFormat, isVideoFormat, type PhotoRecord, type SortField } from "../types/models";

const THUMB_MIN_WIDTH: Record<"sm" | "md" | "lg", number> = {
  sm: 146,
  md: 186,
  lg: 236,
};

const THUMB_ROW_HEIGHT: Record<"sm" | "md" | "lg", number> = {
  sm: 174,
  md: 204,
  lg: 242,
};

const StatusDot: React.FC<{ hasGeo: boolean; isDirty: boolean; hasWarning: boolean }> = ({
  hasGeo,
  isDirty,
  hasWarning,
}) => {
  if (isDirty) {
    return (
      <span
        className="inline-flex items-center gap-1"
        title="Unsaved metadata changes"
        aria-label="Unsaved metadata changes"
      >
        <span
          className="w-2.5 h-2.5 rounded-full shrink-0"
          style={{
            backgroundColor: "var(--dirty)",
            boxShadow: "0 0 8px var(--dirty)",
          }}
        />
      </span>
    );
  }
  if (hasGeo) {
    return (
      <span
        className="inline-flex items-center gap-1"
        title="Geotagged (GPS coordinates present)"
        aria-label="Geotagged"
      >
        <span
          className="w-2.5 h-2.5 rounded-full shrink-0"
          style={{
            backgroundColor: "var(--tagged)",
            boxShadow: "0 0 8px var(--tagged)",
          }}
        />
      </span>
    );
  }
  return (
    <span
      className="inline-flex items-center gap-1"
      title={hasWarning ? "No GPS · Parse warning" : "Untagged (no GPS coordinates)"}
      aria-label="No GPS coordinates"
    >
      <span
        className="w-2.5 h-2.5 rounded-full border-[1.5px] shrink-0"
        style={{
          borderColor: hasWarning ? "var(--danger)" : "var(--muted)",
          backgroundColor: "transparent",
        }}
      />
    </span>
  );
};

// Isolated per-card component subscribing only to its own hover boolean (P1-9)
const PhotoGridCard = React.memo<{
  photo: PhotoRecord;
  globalIdx: number;
  isSelected: boolean;
  isActive: boolean;
  isDirty: boolean;
  thumbSize: "sm" | "md" | "lg";
  onClick: (e: React.MouseEvent, photo: PhotoRecord, idx: number) => void;
  onPreview: (path: string) => void;
  onHover: (path: string | null) => void;
  onDragStartPhoto: (e: React.DragEvent, photo: PhotoRecord) => void;
}>(({ photo, globalIdx, isSelected, isActive, isDirty, thumbSize, onClick, onPreview, onHover, onDragStartPhoto }) => {
  const isHovered = useAppStore((s) => s.hoveredPath === photo.path);
  const raw = isRawFormat(photo.format);
  const video = isVideoFormat(photo.format);

  return (
    <article
      draggable
      onDragStart={(e) => onDragStartPhoto(e, photo)}
      onClick={(e) => onClick(e, photo, globalIdx)}
      onDoubleClick={() => onPreview(photo.path)}
      onMouseEnter={() => onHover(photo.path)}
      onMouseLeave={() => onHover(null)}
      aria-selected={isSelected}
      className="group relative flex flex-col rounded-md border overflow-hidden cursor-pointer grs-transition"
      style={{
        backgroundColor: isSelected ? "var(--elevated)" : "var(--surface)",
        borderColor: isActive
          ? "var(--primary)"
          : isHovered
            ? "var(--primary-hover)"
            : isSelected
              ? "var(--primary)"
              : isDirty
                ? "var(--dirty)"
                : "var(--border-subtle)",
        boxShadow: isActive
          ? "0 0 0 1px var(--primary)"
          : isHovered
            ? "0 0 0 1px var(--primary-hover)"
            : "none",
      }}
    >
      <div className="relative w-full flex-1 min-h-0 overflow-hidden" style={{ backgroundColor: "var(--bg)" }}>
        <img
          src={thumbUrl(photo.path, photo.mtime_ns, thumbSize === "lg" ? "medium" : "grid")}
          alt={photo.file_name}
          decoding="async"
          loading="lazy"
          className="w-full h-full object-cover block"
        />

        {/* Top-Left: Format + Video / XMP pill */}
        <div className="absolute top-1.5 left-1.5 flex items-center gap-1">
          <span
            className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded text-[9px] font-mono-num font-semibold uppercase tracking-wide"
            style={{
              backgroundColor: "rgba(17, 17, 19, 0.80)",
              color: video ? "#38BDF8" : raw ? "#FBBF24" : "#E4E4E7",
              border: "1px solid rgba(255,255,255,0.12)",
            }}
          >
            {video && <Film className="w-2.5 h-2.5" strokeWidth={2} aria-hidden="true" />}
            {photo.format}
          </span>
          {photo.has_sidecar_xmp && (
            <span
              className="px-1 py-0.5 rounded text-[9px] font-mono-num uppercase"
              style={{
                backgroundColor: "rgba(17, 17, 19, 0.80)",
                color: "#93C5FD",
                border: "1px solid rgba(255,255,255,0.12)",
              }}
            >
              XMP
            </span>
          )}
        </div>

        {/* Top-Right: Status Dot + Azimuth indicator */}
        <div className="absolute top-1.5 right-1.5 flex items-center gap-1">
          {photo.geo?.heading_deg != null && (
            <span
              className="p-0.5 rounded"
              style={{
                backgroundColor: "rgba(17, 17, 19, 0.78)",
                color: "#38BDF8",
              }}
              title={`Azimuth ${formatHeading(photo.geo.heading_deg, photo.geo.heading_ref)}`}
            >
              <Compass className="w-3 h-3" strokeWidth={2} aria-hidden="true" />
            </span>
          )}
          <span
            className="px-1.5 py-1 rounded flex items-center gap-1"
            style={{
              backgroundColor: "rgba(17, 17, 19, 0.82)",
              border: "1px solid rgba(255,255,255,0.12)",
            }}
          >
            <StatusDot
              hasGeo={photo.geo != null}
              isDirty={isDirty}
              hasWarning={photo.parse_warning != null}
            />
          </span>
        </div>

        {/* Hover Quick Preview trigger */}
        <button
          type="button"
          onClick={(e) => {
            e.stopPropagation();
            onPreview(photo.path);
          }}
          aria-label={`Open full preview of ${photo.file_name}`}
          title="Lightbox Preview (Space)"
          className="absolute bottom-1.5 right-1.5 p-1 rounded opacity-0 group-hover:opacity-100 focus:opacity-100 grs-transition"
          style={{
            backgroundColor: "rgba(17, 17, 19, 0.82)",
            color: "#FAFAFA",
          }}
        >
          <Maximize2 className="w-3 h-3" strokeWidth={2} aria-hidden="true" />
        </button>

        {photo.parse_warning && (
          <span
            className="absolute bottom-1.5 left-1.5 p-1 rounded"
            style={{ backgroundColor: "rgba(239, 68, 68, 0.88)", color: "#FFF" }}
            title={photo.parse_warning}
          >
            <AlertTriangle className="w-3 h-3" strokeWidth={2} aria-hidden="true" />
          </span>
        )}
      </div>

      {/* Bottom Metadata Footer */}
      <div className="px-2 py-1.5 space-y-0.5 shrink-0">
        <div className="flex items-center justify-between gap-1">
          <span className="text-[11px] font-semibold truncate" title={photo.file_name}>
            {photo.file_name}
          </span>
          {(photo.editorial.rating ?? 0) > 0 && (
            <span
              className="inline-flex items-center gap-0.5 text-[10px] font-mono-num shrink-0"
              style={{ color: "var(--dirty)" }}
            >
              <Star className="w-2.5 h-2.5" fill="currentColor" strokeWidth={1.5} aria-hidden="true" />
              {photo.editorial.rating}
            </span>
          )}
        </div>

        <div
          className="text-[10px] font-mono-num truncate"
          style={{ color: "var(--muted)" }}
          title={formatExposureShort(photo.camera)}
        >
          {formatExposureShort(photo.camera)}
        </div>

        <div className="flex items-center justify-between gap-1 text-[10px]">
          <span
            className="truncate"
            style={{
              color: isDirty
                ? "var(--dirty)"
                : photo.geo
                  ? "var(--tagged)"
                  : "var(--muted)",
            }}
          >
            {photo.location.city
              ? `${photo.location.city}${photo.location.country_code ? `, ${photo.location.country_code}` : ""}`
              : photo.geo
                ? formatCoordPair(photo.geo.lat, photo.geo.lon, 3)
                : "No GPS"}
          </span>
          <span className="font-mono-num shrink-0" style={{ color: "var(--muted)" }}>
            {formatFileSize(photo.file_size)}
          </span>
        </div>
      </div>
    </article>
  );
});
PhotoGridCard.displayName = "PhotoGridCard";

// Isolated per-row component subscribing only to its own hover boolean (P1-9)
const PhotoTableRow = React.memo<{
  photo: PhotoRecord;
  index: number;
  size: number;
  start: number;
  isSelected: boolean;
  isActive: boolean;
  isDirty: boolean;
  onClick: (e: React.MouseEvent, photo: PhotoRecord, idx: number) => void;
  onPreview: (path: string) => void;
  onHover: (path: string | null) => void;
  onDragStartPhoto: (e: React.DragEvent, photo: PhotoRecord) => void;
}>(({ photo, index, size, start, isSelected, isActive, isDirty, onClick, onPreview, onHover, onDragStartPhoto }) => {
  const isHovered = useAppStore((s) => s.hoveredPath === photo.path);
  const video = isVideoFormat(photo.format);

  return (
    <div
      role="row"
      draggable
      onDragStart={(e) => onDragStartPhoto(e, photo)}
      aria-selected={isSelected}
      onClick={(e) => onClick(e, photo, index)}
      onDoubleClick={() => onPreview(photo.path)}
      onMouseEnter={() => onHover(photo.path)}
      onMouseLeave={() => onHover(null)}
      className="grid items-center px-2 border-b text-xs cursor-pointer grs-transition"
      style={{
        position: "absolute",
        top: 0,
        left: 0,
        width: "100%",
        height: `${size}px`,
        transform: `translateY(${start}px)`,
        gridTemplateColumns:
          "28px minmax(140px,1.4fr) 58px 132px minmax(150px,1.2fr) 68px 72px minmax(105px,1fr) 74px 66px",
        backgroundColor: isActive
          ? "var(--primary-bg)"
          : isSelected
            ? "color-mix(in srgb, var(--primary) 10%, var(--surface))"
            : isHovered
              ? "var(--hover)"
              : isDirty
                ? "var(--dirty-bg)"
                : index % 2 === 0
                  ? "var(--bg)"
                  : "var(--surface)",
        borderColor: "var(--border-subtle)",
      }}
    >
      <div className="flex items-center justify-center">
        <StatusDot
          hasGeo={photo.geo != null}
          isDirty={isDirty}
          hasWarning={photo.parse_warning != null}
        />
      </div>
      <div className="flex items-center gap-1.5 min-w-0 pr-2">
        {video && (
          <Film
            className="w-3.5 h-3.5 shrink-0"
            style={{ color: "var(--primary-text)" }}
            strokeWidth={1.75}
            aria-hidden="true"
          />
        )}
        <span className="truncate font-medium">{photo.file_name}</span>
        {photo.has_sidecar_xmp && (
          <span
            className="text-[9px] font-mono-num px-1 rounded shrink-0"
            style={{ backgroundColor: "var(--elevated)", color: "var(--muted)" }}
            title="Has XMP sidecar"
          >
            XMP
          </span>
        )}
      </div>
      <span
        className="font-mono-num text-[10px] uppercase"
        style={{
          color: video
            ? "var(--primary-text)"
            : isRawFormat(photo.format)
              ? "var(--dirty)"
              : "var(--muted)",
        }}
      >
        {photo.format}
      </span>
      <span className="font-mono-num text-[11px] truncate" style={{ color: "var(--muted)" }}>
        {formatTakenAt(photo.taken_at)}
      </span>
      <span
        className="font-mono-num text-[11px] truncate"
        style={{
          color: isDirty ? "var(--dirty)" : photo.geo ? "var(--tagged)" : "var(--muted)",
        }}
      >
        {photo.geo ? formatCoordPair(photo.geo.lat, photo.geo.lon, 5) : "—"}
      </span>
      <span className="font-mono-num text-[11px] text-right pr-2" style={{ color: "var(--muted)" }}>
        {formatAltitude(photo.geo?.altitude_m)}
      </span>
      <span className="font-mono-num text-[11px] truncate" style={{ color: "var(--muted)" }}>
        {formatHeading(photo.geo?.heading_deg, photo.geo?.heading_ref)}
      </span>
      <span className="text-[11px] truncate pr-1">
        {[photo.location.city, photo.location.country_code].filter(Boolean).join(", ") || "—"}
      </span>
      <span className="inline-flex items-center gap-0.5" style={{ color: "var(--dirty)" }}>
        {(photo.editorial.rating ?? 0) > 0 ? (
          Array.from({ length: photo.editorial.rating ?? 0 }).map((_, i) => (
            <Star key={i} className="w-2.5 h-2.5" fill="currentColor" strokeWidth={1.5} aria-hidden="true" />
          ))
        ) : (
          <span className="text-[11px]" style={{ color: "var(--muted)" }}>
            —
          </span>
        )}
      </span>
      <span className="font-mono-num text-[11px] text-right" style={{ color: "var(--muted)" }}>
        {formatFileSize(photo.file_size)}
      </span>
    </div>
  );
});
PhotoTableRow.displayName = "PhotoTableRow";

export const PhotoGrid: React.FC = () => {
  const photos = useAppStore((s) => s.photos);
  const dirtyPatches = useAppStore((s) => s.dirtyPatches);
  const activePath = useAppStore((s) => s.activePath);
  const selectedPaths = useAppStore((s) => s.selectedPaths);
  const setHoveredPath = useAppStore((s) => s.setHoveredPath);

  const gpsFilter = useAppStore((s) => s.gpsFilter);
  const mediaQuickFilter = useAppStore((s) => s.mediaQuickFilter);
  const rawOnly = useAppStore((s) => s.rawOnly);
  const formatFilter = useAppStore((s) => s.formatFilter);
  const minRating = useAppStore((s) => s.minRating);
  const searchText = useAppStore((s) => s.searchText);
  const nearbyRadiusKm = useAppStore((s) => s.nearbyRadiusKm);
  const sortBy = useAppStore((s) => s.sortBy);
  const sortDesc = useAppStore((s) => s.sortDesc);
  const setSort = useAppStore((s) => s.setSort);

  const viewMode = useAppStore((s) => s.viewMode);
  const thumbSize = useAppStore((s) => s.thumbSize);

  const selectSingle = useAppStore((s) => s.selectSingle);
  const toggleSelect = useAppStore((s) => s.toggleSelect);
  const selectRange = useAppStore((s) => s.selectRange);
  const selectAll = useAppStore((s) => s.selectAll);
  const setPreviewPath = useAppStore((s) => s.setPreviewPath);
  const requestMapFocus = useAppStore((s) => s.requestMapFocus);
  const pickAndScanFolder = useAppStore((s) => s.pickAndScanFolder);
  const pickAndOpenFiles = useAppStore((s) => s.pickAndOpenFiles);

  const scrollParentRef = useRef<HTMLDivElement>(null);
  const [containerWidth, setContainerWidth] = useState(720);

  // P1-9: only include activePath in filter dependency when nearbyRadiusKm is active
  const nearbyAnchorPath = nearbyRadiusKm !== null ? activePath : null;

  const filteredPhotos = useMemo(
    () =>
      getFilteredSortedPhotos({
        photos,
        dirtyPatches,
        activePath: nearbyAnchorPath,
        gpsFilter,
        mediaQuickFilter,
        rawOnly,
        formatFilter,
        minRating,
        searchText,
        nearbyRadiusKm,
        sortBy,
        sortDesc,
      }),
    [
      photos,
      dirtyPatches,
      nearbyAnchorPath,
      gpsFilter,
      mediaQuickFilter,
      rawOnly,
      formatFilter,
      minRating,
      searchText,
      nearbyRadiusKm,
      sortBy,
      sortDesc,
    ],
  );

  const orderedPaths = useMemo(() => filteredPhotos.map((p) => p.path), [filteredPhotos]);
  const selectedSet = useMemo(() => new Set(selectedPaths), [selectedPaths]);

  useEffect(() => {
    const el = scrollParentRef.current;
    if (!el) return;
    const ro = new ResizeObserver((entries) => {
      for (const entry of entries) {
        setContainerWidth(Math.max(240, entry.contentRect.width));
      }
    });
    ro.observe(el);
    setContainerWidth(Math.max(240, el.clientWidth));
    return () => ro.disconnect();
  }, []);

  const colCount = useMemo(() => {
    if (viewMode === "table") return 1;
    const gap = 8;
    const padding = 16;
    const usable = Math.max(180, containerWidth - padding);
    return Math.max(1, Math.floor((usable + gap) / (THUMB_MIN_WIDTH[thumbSize] + gap)));
  }, [containerWidth, thumbSize, viewMode]);

  const rowCount =
    viewMode === "table"
      ? filteredPhotos.length
      : Math.ceil(filteredPhotos.length / colCount);

  const rowVirtualizer = useVirtualizer({
    count: rowCount,
    getScrollElement: () => scrollParentRef.current,
    estimateSize: () => (viewMode === "table" ? 34 : THUMB_ROW_HEIGHT[thumbSize]),
    overscan: 6,
  });

  const scrollToPhoto = useCallback(
    (path: string) => {
      const idx = orderedPaths.indexOf(path);
      if (idx < 0) return;
      const targetRow = viewMode === "table" ? idx : Math.floor(idx / colCount);
      rowVirtualizer.scrollToIndex(targetRow, { align: "auto" });
    },
    [orderedPaths, viewMode, colCount, rowVirtualizer],
  );

  const handleDragStartPhoto = useCallback(
    (e: React.DragEvent, photo: PhotoRecord) => {
      const pathsToDrag = selectedSet.has(photo.path) ? selectedPaths : [photo.path];
      e.dataTransfer.setData("application/x-grs-paths", JSON.stringify(pathsToDrag));
      e.dataTransfer.effectAllowed = "link";
    },
    [selectedSet, selectedPaths],
  );

  const handleCardClick = useCallback(
    (e: React.MouseEvent, photo: PhotoRecord, index: number) => {
      if (e.shiftKey) {
        selectRange(orderedPaths, index);
      } else if (e.ctrlKey || e.metaKey) {
        toggleSelect(photo.path, index);
      } else {
        selectSingle(photo.path, index);
        if (photo.geo) {
          requestMapFocus(photo.geo.lat, photo.geo.lon);
        }
      }
    },
    [orderedPaths, selectRange, toggleSelect, selectSingle, requestMapFocus],
  );

  const handleKeyDown = useCallback(
    (e: React.KeyboardEvent) => {
      if (filteredPhotos.length === 0) return;
      const target = e.target as HTMLElement | null;
      if (target && (target.tagName === "INPUT" || target.tagName === "TEXTAREA" || target.tagName === "SELECT")) {
        return;
      }

      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "a") {
        e.preventDefault();
        selectAll(orderedPaths);
        return;
      }

      const currentIdx = activePath ? orderedPaths.indexOf(activePath) : -1;
      let nextIdx = currentIdx;

      if (e.key === "ArrowRight") {
        e.preventDefault();
        nextIdx = Math.min(filteredPhotos.length - 1, currentIdx < 0 ? 0 : currentIdx + 1);
      } else if (e.key === "ArrowLeft") {
        e.preventDefault();
        nextIdx = Math.max(0, currentIdx < 0 ? 0 : currentIdx - 1);
      } else if (e.key === "ArrowDown") {
        e.preventDefault();
        const step = viewMode === "table" ? 1 : colCount;
        nextIdx = Math.min(filteredPhotos.length - 1, currentIdx < 0 ? 0 : currentIdx + step);
      } else if (e.key === "ArrowUp") {
        e.preventDefault();
        const step = viewMode === "table" ? 1 : colCount;
        nextIdx = Math.max(0, currentIdx < 0 ? 0 : currentIdx - step);
      } else if (e.key === " " && activePath) {
        e.preventDefault();
        setPreviewPath(activePath);
        return;
      } else {
        return;
      }

      if (nextIdx >= 0 && nextIdx !== currentIdx) {
        const photo = filteredPhotos[nextIdx];
        if (e.shiftKey) {
          selectRange(orderedPaths, nextIdx);
        } else {
          selectSingle(photo.path, nextIdx);
        }
        scrollToPhoto(photo.path);
      }
    },
    [
      filteredPhotos,
      orderedPaths,
      activePath,
      viewMode,
      colCount,
      selectAll,
      selectRange,
      selectSingle,
      setPreviewPath,
      scrollToPhoto,
    ],
  );

  const renderSortIcon = (field: SortField) => {
    if (sortBy !== field) return null;
    return sortDesc ? (
      <ArrowDown className="w-3 h-3 inline ml-0.5" strokeWidth={2} aria-hidden="true" />
    ) : (
      <ArrowUp className="w-3 h-3 inline ml-0.5" strokeWidth={2} aria-hidden="true" />
    );
  };

  if (photos.length === 0) {
    return (
      <div
        className="flex-1 flex flex-col items-center justify-center p-8 text-center"
        style={{ backgroundColor: "var(--bg)" }}
      >
        <div
          className="w-12 h-12 rounded-xl flex items-center justify-center mb-3 border"
          style={{
            backgroundColor: "var(--surface)",
            borderColor: "var(--border)",
            color: "var(--muted)",
          }}
        >
          <ImageIcon className="w-6 h-6" strokeWidth={1.5} aria-hidden="true" />
        </div>
        <h2 className="text-sm font-semibold mb-1">No media loaded</h2>
        <p className="text-xs max-w-sm mb-4" style={{ color: "var(--muted)" }}>
          Open a folder, select individual JPEG / PNG / MP4 / RAW files, or drag &amp; drop media
          straight onto this window to inspect EXIF metadata and geotag at 12-thread Rust speed.
        </p>
        <div className="flex items-center gap-2">
          <button
            type="button"
            onClick={() => void pickAndScanFolder()}
            className="inline-flex items-center gap-1.5 px-3.5 py-2 rounded-md text-xs font-semibold grs-transition"
            style={{ backgroundColor: "var(--primary)", color: "var(--on-primary)" }}
          >
            <FolderOpen className="w-4 h-4" strokeWidth={1.75} aria-hidden="true" />
            <span>Open Folder</span>
          </button>
          <button
            type="button"
            onClick={() => void pickAndOpenFiles()}
            className="inline-flex items-center gap-1.5 px-3.5 py-2 rounded-md text-xs font-medium border grs-transition hover:bg-[var(--hover)]"
            style={{
              backgroundColor: "var(--elevated)",
              borderColor: "var(--border)",
              color: "var(--fg)",
            }}
          >
            <ImageIcon className="w-4 h-4" strokeWidth={1.75} aria-hidden="true" />
            <span>Select Files (JPG/PNG/MP4)</span>
          </button>
        </div>
      </div>
    );
  }

  return (
    <section
      aria-label="Photo catalog"
      tabIndex={0}
      onKeyDown={handleKeyDown}
      className="flex flex-col h-full min-h-0 select-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-[var(--ring)] focus:outline-none"
      style={{ backgroundColor: "var(--bg)" }}
    >
      {/* Compact Catalog Sub-header */}
      <div
        className="h-7 px-3 border-b flex items-center justify-between gap-2 text-[11px] shrink-0 overflow-hidden"
        style={{
          backgroundColor: "var(--surface)",
          borderColor: "var(--border-subtle)",
          color: "var(--muted)",
        }}
      >
        <div className="flex items-center gap-2.5 min-w-0 whitespace-nowrap">
          <span className="font-mono-num shrink-0">
            Showing <strong style={{ color: "var(--fg)" }}>{filteredPhotos.length}</strong> of{" "}
            {photos.length}
          </span>
          <span className="hidden lg:inline-flex items-center gap-2 text-[10px] shrink-0">
            <span className="inline-flex items-center gap-1">
              <span
                className="w-2 h-2 rounded-full"
                style={{ backgroundColor: "var(--tagged)" }}
                aria-hidden="true"
              />
              GPS
            </span>
            <span className="inline-flex items-center gap-1">
              <span
                className="w-2 h-2 rounded-full"
                style={{ backgroundColor: "var(--dirty)" }}
                aria-hidden="true"
              />
              Modified
            </span>
            <span className="inline-flex items-center gap-1">
              <span
                className="w-2 h-2 rounded-full border"
                style={{ borderColor: "var(--muted)" }}
                aria-hidden="true"
              />
              Untagged
            </span>
          </span>
        </div>

        <div className="flex items-center gap-1.5 shrink-0 whitespace-nowrap">
          <label className="inline-flex items-center gap-1 whitespace-nowrap">
            <span>Sort:</span>
            <select
              value={sortBy}
              onChange={(e) => setSort(e.target.value as SortField)}
              aria-label="Sort photos by"
              className="bg-transparent text-[11px] font-medium rounded px-1 whitespace-nowrap focus-visible:ring-2 focus-visible:ring-[var(--ring)] focus:outline-none"
              style={{ color: "var(--fg)" }}
            >
              <option value="taken_at" style={{ backgroundColor: "var(--surface)" }}>
                Date Taken
              </option>
              <option value="file_name" style={{ backgroundColor: "var(--surface)" }}>
                File Name
              </option>
              <option value="city" style={{ backgroundColor: "var(--surface)" }}>
                City
              </option>
              <option value="rating" style={{ backgroundColor: "var(--surface)" }}>
                Rating
              </option>
              <option value="file_size" style={{ backgroundColor: "var(--surface)" }}>
                File Size
              </option>
            </select>
          </label>
          <button
            type="button"
            onClick={() => setSort(sortBy)}
            aria-label={sortDesc ? "Sort ascending" : "Sort descending"}
            className="px-1 py-0.5 rounded hover:bg-[var(--hover)] font-mono-num shrink-0"
            style={{ color: "var(--fg)" }}
          >
            {sortDesc ? "DESC" : "ASC"}
          </button>
        </div>
      </div>

      {/* Table Header when in Details Table mode */}
      {viewMode === "table" && (
        <div
          role="row"
          className="grid items-center px-2 h-7 border-b text-[10px] font-semibold uppercase tracking-wider shrink-0"
          style={{
            gridTemplateColumns:
              "28px minmax(140px,1.4fr) 58px 132px minmax(150px,1.2fr) 68px 72px minmax(105px,1fr) 74px 66px",
            backgroundColor: "var(--elevated)",
            borderColor: "var(--border)",
            color: "var(--muted)",
          }}
        >
          <span className="text-center" title="GPS / Edit status">
            GPS
          </span>
          <button
            type="button"
            onClick={() => setSort("file_name")}
            className="text-left hover:text-[var(--fg)] truncate"
          >
            File{renderSortIcon("file_name")}
          </button>
          <span>Fmt</span>
          <button
            type="button"
            onClick={() => setSort("taken_at")}
            className="text-left hover:text-[var(--fg)] truncate"
          >
            Taken At{renderSortIcon("taken_at")}
          </button>
          <span>Coordinates</span>
          <span className="text-right pr-2">Alt</span>
          <span>Heading</span>
          <button
            type="button"
            onClick={() => setSort("city")}
            className="text-left hover:text-[var(--fg)] truncate"
          >
            Location{renderSortIcon("city")}
          </button>
          <button
            type="button"
            onClick={() => setSort("rating")}
            className="text-left hover:text-[var(--fg)] truncate"
          >
            Rating{renderSortIcon("rating")}
          </button>
          <button
            type="button"
            onClick={() => setSort("file_size")}
            className="text-right hover:text-[var(--fg)] truncate"
          >
            Size{renderSortIcon("file_size")}
          </button>
        </div>
      )}

      {/* Virtualized Scroll Viewport */}
      <div ref={scrollParentRef} className="flex-1 overflow-y-auto overflow-x-hidden relative">
        {filteredPhotos.length === 0 ? (
          <div className="p-8 text-center text-xs" style={{ color: "var(--muted)" }}>
            No media items match the current filters.
          </div>
        ) : (
          <div
            style={{
              height: `${rowVirtualizer.getTotalSize()}px`,
              width: "100%",
              position: "relative",
            }}
          >
            {rowVirtualizer.getVirtualItems().map((virtualRow) => {
              if (viewMode === "table") {
                const photo = filteredPhotos[virtualRow.index];
                if (!photo) return null;
                return (
                  <PhotoTableRow
                    key={photo.path}
                    photo={photo}
                    index={virtualRow.index}
                    size={virtualRow.size}
                    start={virtualRow.start}
                    isSelected={selectedSet.has(photo.path)}
                    isActive={activePath === photo.path}
                    isDirty={photo.path in dirtyPatches}
                    onClick={handleCardClick}
                    onPreview={setPreviewPath}
                    onHover={setHoveredPath}
                    onDragStartPhoto={handleDragStartPhoto}
                  />
                );
              }

              const startIndex = virtualRow.index * colCount;
              const rowItems = filteredPhotos.slice(startIndex, startIndex + colCount);

              return (
                <div
                  key={virtualRow.key}
                  className="grid gap-2 px-2 py-1"
                  style={{
                    position: "absolute",
                    top: 0,
                    left: 0,
                    width: "100%",
                    height: `${virtualRow.size}px`,
                    transform: `translateY(${virtualRow.start}px)`,
                    gridTemplateColumns: `repeat(${colCount}, minmax(0, 1fr))`,
                  }}
                >
                  {rowItems.map((photo, offset) => (
                    <PhotoGridCard
                      key={photo.path}
                      photo={photo}
                      globalIdx={startIndex + offset}
                      isSelected={selectedSet.has(photo.path)}
                      isActive={activePath === photo.path}
                      isDirty={photo.path in dirtyPatches}
                      thumbSize={thumbSize}
                      onClick={handleCardClick}
                      onPreview={setPreviewPath}
                      onHover={setHoveredPath}
                      onDragStartPhoto={handleDragStartPhoto}
                    />
                  ))}
                </div>
              );
            })}
          </div>
        )}
      </div>
    </section>
  );
};
