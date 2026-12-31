import React, { useEffect, useMemo, useRef, useState } from "react";
import {
  ChevronLeft,
  ChevronRight,
  Compass,
  Eye,
  EyeOff,
  Film,
  MapPin,
  X,
  ZoomIn,
  ZoomOut,
} from "lucide-react";
import {
  formatAltitude,
  formatCoordPair,
  formatExposureShort,
  formatHeading,
  formatTakenAt,
} from "../lib/format";
import { isTauriRuntime, mediaUrl, previewUrl } from "../lib/tauriApi";
import { getFilteredSortedPhotos, useAppStore } from "../store/useAppStore";
import { isVideoFormat } from "../types/models";

export const PreviewModal: React.FC = () => {
  const previewPath = useAppStore((s) => s.previewPath);
  const setPreviewPath = useAppStore((s) => s.setPreviewPath);
  const selectSingle = useAppStore((s) => s.selectSingle);

  const photos = useAppStore((s) => s.photos);
  const dirtyPatches = useAppStore((s) => s.dirtyPatches);
  const activePath = useAppStore((s) => s.activePath);
  const gpsFilter = useAppStore((s) => s.gpsFilter);
  const mediaQuickFilter = useAppStore((s) => s.mediaQuickFilter);
  const rawOnly = useAppStore((s) => s.rawOnly);
  const formatFilter = useAppStore((s) => s.formatFilter);
  const minRating = useAppStore((s) => s.minRating);
  const searchText = useAppStore((s) => s.searchText);
  const nearbyRadiusKm = useAppStore((s) => s.nearbyRadiusKm);
  const sortBy = useAppStore((s) => s.sortBy);
  const sortDesc = useAppStore((s) => s.sortDesc);

  const [zoom, setZoom] = useState<1 | 1.75 | 2.5>(1);
  const [showHud, setShowHud] = useState(true);
  const closeBtnRef = useRef<HTMLButtonElement>(null);
  const returnFocusRef = useRef<HTMLElement | null>(null);

  const list = useMemo(
    () =>
      getFilteredSortedPhotos({
        photos,
        dirtyPatches,
        activePath,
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
      activePath,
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

  const currentIdx = previewPath ? list.findIndex((p) => p.path === previewPath) : -1;
  const photo = currentIdx >= 0 ? list[currentIdx] : null;

  useEffect(() => {
    if (previewPath) {
      returnFocusRef.current = document.activeElement as HTMLElement | null;
      setZoom(1);
      window.setTimeout(() => closeBtnRef.current?.focus(), 0);
    } else if (returnFocusRef.current) {
      returnFocusRef.current.focus();
      returnFocusRef.current = null;
    }
  }, [previewPath]);

  const navigate = (delta: number) => {
    if (list.length === 0 || currentIdx < 0) return;
    const nextIdx = (currentIdx + delta + list.length) % list.length;
    const nextPhoto = list[nextIdx];
    setPreviewPath(nextPhoto.path);
    selectSingle(nextPhoto.path, nextIdx);
    setZoom(1);
  };

  useEffect(() => {
    if (!previewPath) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        setPreviewPath(null);
      } else if (e.key === "ArrowRight") {
        e.preventDefault();
        navigate(1);
      } else if (e.key === "ArrowLeft") {
        e.preventDefault();
        navigate(-1);
      } else if (e.key === "z" || e.key === "Z") {
        e.preventDefault();
        setZoom((z) => (z === 1 ? 1.75 : z === 1.75 ? 2.5 : 1));
      } else if (e.key === "i" || e.key === "I") {
        e.preventDefault();
        setShowHud((h) => !h);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [previewPath, currentIdx, list]);

  if (!previewPath || !photo) return null;

  const isVideo = isVideoFormat(photo.format);
  const videoSrc = isVideo ? mediaUrl(photo.path, photo.mtime_ns) : "";
  const cycleZoom = () => setZoom((z) => (z === 1 ? 1.75 : z === 1.75 ? 2.5 : 1));

  return (
    <div
      role="dialog"
      aria-modal="true"
      aria-label={`Full resolution preview of ${photo.file_name}`}
      className="fixed inset-0 z-50 flex flex-col"
      style={{ backgroundColor: "rgba(7, 7, 9, 0.94)", backdropFilter: "blur(6px)" }}
    >
      {/* Top Lightbox Header */}
      <div
        className="h-11 px-4 flex items-center justify-between border-b shrink-0"
        style={{ borderColor: "rgba(255,255,255,0.1)", color: "#F4F4F5" }}
      >
        <div className="flex items-center gap-3 min-w-0">
          <span className="font-semibold text-sm truncate">{photo.file_name}</span>
          <span className="font-mono-num text-xs text-zinc-400">
            {currentIdx + 1} / {list.length}
          </span>
          <span className="font-mono-num text-[11px] px-1.5 py-0.5 rounded bg-zinc-800 text-zinc-200 uppercase">
            {photo.format}
          </span>
        </div>

        <div className="flex items-center gap-1.5">
          {!isVideo && (
            <button
              type="button"
              onClick={cycleZoom}
              aria-label={zoom === 1 ? "Zoom in" : "Reset zoom"}
              className="inline-flex items-center gap-1 px-2.5 py-1 rounded text-xs font-mono-num bg-zinc-800 hover:bg-zinc-700 text-zinc-100 grs-transition"
            >
              {zoom === 1 ? (
                <ZoomIn className="w-3.5 h-3.5" strokeWidth={1.75} aria-hidden="true" />
              ) : (
                <ZoomOut className="w-3.5 h-3.5" strokeWidth={1.75} aria-hidden="true" />
              )}
              <span>{Math.round(zoom * 100)}%</span>
            </button>
          )}

          <button
            type="button"
            onClick={() => setShowHud((h) => !h)}
            aria-label={showHud ? "Hide EXIF overlay" : "Show EXIF overlay"}
            aria-pressed={showHud}
            className="inline-flex items-center gap-1 px-2.5 py-1 rounded text-xs bg-zinc-800 hover:bg-zinc-700 text-zinc-100 grs-transition"
          >
            {showHud ? (
              <Eye className="w-3.5 h-3.5" strokeWidth={1.75} aria-hidden="true" />
            ) : (
              <EyeOff className="w-3.5 h-3.5" strokeWidth={1.75} aria-hidden="true" />
            )}
            <span>HUD</span>
          </button>

          <button
            ref={closeBtnRef}
            type="button"
            onClick={() => setPreviewPath(null)}
            aria-label="Close preview lightbox"
            className="p-1.5 rounded bg-zinc-800 hover:bg-zinc-700 text-zinc-100 grs-transition"
          >
            <X className="w-4 h-4" strokeWidth={2} aria-hidden="true" />
          </button>
        </div>
      </div>

      {/* Main Image Stage */}
      <div className="relative flex-1 min-h-0 flex items-center justify-center overflow-auto p-6">
        <button
          type="button"
          onClick={() => navigate(-1)}
          aria-label="Previous photo"
          className="fixed left-4 top-1/2 -translate-y-1/2 z-10 p-2.5 rounded-full bg-zinc-900/80 hover:bg-zinc-800 text-zinc-100 border border-zinc-700 grs-transition"
        >
          <ChevronLeft className="w-5 h-5" strokeWidth={2} aria-hidden="true" />
        </button>

        {isVideo ? (
          isTauriRuntime() && videoSrc ? (
            <video
              key={photo.path}
              src={videoSrc}
              controls
              playsInline
              className="max-h-full max-w-full rounded shadow-2xl bg-black"
            />
          ) : (
            <div className="flex flex-col items-center justify-center gap-3 p-10 rounded-xl border border-zinc-700 bg-zinc-900/90 text-zinc-200 max-w-md text-center">
              <Film className="w-10 h-10 text-sky-400" strokeWidth={1.5} aria-hidden="true" />
              <div className="text-sm font-semibold">{photo.file_name}</div>
              <p className="text-xs text-zinc-400">
                Native MP4/MOV HTTP 206 byte-range video playback streams directly via the{" "}
                <code className="font-mono-num text-sky-300">media://</code> protocol in the Tauri
                desktop app.
              </p>
            </div>
          )
        ) : (
          <img
            src={previewUrl(photo.path, photo.mtime_ns)}
            alt={photo.file_name}
            decoding="async"
            onClick={cycleZoom}
            className="max-h-full max-w-full object-contain rounded shadow-2xl cursor-zoom-in"
            style={{
              transform: `scale(${zoom})`,
              transformOrigin: "center center",
              transition: "transform 180ms ease",
            }}
          />
        )}

        <button
          type="button"
          onClick={() => navigate(1)}
          aria-label="Next photo"
          className="fixed right-4 top-1/2 -translate-y-1/2 z-10 p-2.5 rounded-full bg-zinc-900/80 hover:bg-zinc-800 text-zinc-100 border border-zinc-700 grs-transition"
        >
          <ChevronRight className="w-5 h-5" strokeWidth={2} aria-hidden="true" />
        </button>
      </div>

      {/* Bottom EXIF + GPS HUD Bar */}
      {showHud && (
        <div
          className="px-5 py-2.5 border-t flex flex-wrap items-center justify-between gap-4 text-xs shrink-0"
          style={{
            backgroundColor: "rgba(17, 17, 19, 0.9)",
            borderColor: "rgba(255,255,255,0.1)",
            color: "#E4E4E7",
          }}
        >
          <div className="flex flex-wrap items-center gap-4">
            <span className="font-medium">
              {[photo.camera.make, photo.camera.model].filter(Boolean).join(" ") || "Camera"}
            </span>
            <span className="font-mono-num text-zinc-300">{formatExposureShort(photo.camera)}</span>
            <span className="font-mono-num text-zinc-400">{formatTakenAt(photo.taken_at)}</span>
          </div>

          <div className="flex flex-wrap items-center gap-4 font-mono-num">
            {photo.geo ? (
              <>
                <span className="inline-flex items-center gap-1.5 text-emerald-400">
                  <MapPin className="w-3.5 h-3.5" strokeWidth={2} aria-hidden="true" />
                  {formatCoordPair(photo.geo.lat, photo.geo.lon, 6)}
                </span>
                <span className="text-zinc-300">{formatAltitude(photo.geo.altitude_m)}</span>
                {photo.geo.heading_deg != null && (
                  <span className="inline-flex items-center gap-1 text-sky-400">
                    <Compass className="w-3.5 h-3.5" strokeWidth={1.75} aria-hidden="true" />
                    {formatHeading(photo.geo.heading_deg, photo.geo.heading_ref)}
                  </span>
                )}
              </>
            ) : (
              <span className="text-zinc-500">No GPS coordinates</span>
            )}
          </div>
        </div>
      )}
    </div>
  );
};
