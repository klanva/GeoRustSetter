import React, { useEffect, useMemo, useState } from "react";
import { Check, FolderOpen, Loader2, Route, X } from "lucide-react";
import { formatAltitude, formatCoordPair, formatHeading } from "../lib/format";
import { previewTrackSync } from "../lib/tauriApi";
import { getEffectivePhotos, useAppStore } from "../store/useAppStore";
import type { MetadataPatch, TrackSyncMatch, TrackSyncOptions } from "../types/models";

export const GpxSyncDialog: React.FC = () => {
  const open = useAppStore((s) => s.showGpxDialog);
  const setOpen = useAppStore((s) => s.setShowGpxDialog);
  const photos = useAppStore((s) => s.photos);
  const dirtyPatches = useAppStore((s) => s.dirtyPatches);
  const selectedPaths = useAppStore((s) => s.selectedPaths);
  const tracks = useAppStore((s) => s.tracks);
  const pickAndLoadTracks = useAppStore((s) => s.pickAndLoadTracks);
  const patchMultipleDistinct = useAppStore((s) => s.patchMultipleDistinct);
  const pushToast = useAppStore((s) => s.pushToast);

  const [scope, setScope] = useState<"selected" | "all">("all");
  const [clockOffsetSecs, setClockOffsetSecs] = useState(0);
  const [tzOffsetMins, setTzOffsetMins] = useState(0);
  const [maxDiffSecs, setMaxDiffSecs] = useState(300);
  const [interpolate, setInterpolate] = useState(true);
  const [computeHeading, setComputeHeading] = useState(true);
  const [pastOnly, setPastOnly] = useState(false);

  const [matches, setMatches] = useState<TrackSyncMatch[]>([]);
  const [computing, setComputing] = useState(false);

  const effectivePhotos = useMemo(
    () => getEffectivePhotos(photos, dirtyPatches),
    [photos, dirtyPatches],
  );

  const targetPhotos = useMemo(() => {
    if (scope === "selected" && selectedPaths.length > 0) {
      const set = new Set(selectedPaths);
      return effectivePhotos.filter((p) => set.has(p.path));
    }
    return effectivePhotos;
  }, [scope, selectedPaths, effectivePhotos]);

  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") setOpen(false);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open, setOpen]);

  useEffect(() => {
    if (!open) return;
    if (tracks.length === 0 || targetPhotos.length === 0) {
      setMatches([]);
      return;
    }

    let cancelled = false;
    setComputing(true);
    const opts: TrackSyncOptions = {
      max_diff_secs: maxDiffSecs,
      interpolate,
      past_points_only: pastOnly,
      compute_heading: computeHeading,
      camera_clock_offset_secs: clockOffsetSecs,
      timezone_offset_secs: tzOffsetMins * 60,
    };

    void previewTrackSync(targetPhotos, tracks, opts)
      .then((res) => {
        if (!cancelled) {
          setMatches(res);
          setComputing(false);
        }
      })
      .catch(() => {
        if (!cancelled) {
          setMatches([]);
          setComputing(false);
        }
      });

    return () => {
      cancelled = true;
    };
  }, [
    open,
    tracks,
    targetPhotos,
    maxDiffSecs,
    interpolate,
    pastOnly,
    computeHeading,
    clockOffsetSecs,
    tzOffsetMins,
  ]);

  if (!open) return null;

  const handleApply = () => {
    if (matches.length === 0) return;
    const entries: Array<{ path: string; patch: MetadataPatch }> = matches.map((m) => ({
      path: m.photo_path,
      patch: {
        lat: { op: "set", value: Number(m.lat.toFixed(6)) },
        lon: { op: "set", value: Number(m.lon.toFixed(6)) },
        altitude_m:
          m.altitude_m != null
            ? { op: "set", value: Math.round(m.altitude_m * 10) / 10 }
            : { op: "unchanged" },
        heading_deg:
          m.heading_deg != null
            ? { op: "set", value: Math.round(m.heading_deg * 10) / 10 }
            : { op: "unchanged" },
        heading_ref:
          m.heading_deg != null ? { op: "set", value: "TrueNorth" } : { op: "unchanged" },
      },
    }));
    patchMultipleDistinct(entries);
    pushToast(
      "success",
      `Matched ${matches.length} photo(s) from GPS track`,
      "Queued in unsaved edits — press Ctrl+S to write to disk.",
    );
    setOpen(false);
  };

  return (
    <div
      role="dialog"
      aria-modal="true"
      aria-label="Synchronize photos with GPS tracks"
      className="fixed inset-0 z-50 flex items-center justify-center p-4"
      style={{ backgroundColor: "rgba(0, 0, 0, 0.62)", backdropFilter: "blur(4px)" }}
    >
      <div
        className="w-full max-w-2xl rounded-lg border flex flex-col max-h-[88vh] overflow-hidden"
        style={{
          backgroundColor: "var(--surface)",
          borderColor: "var(--border)",
          boxShadow: "var(--shadow-lg)",
        }}
      >
        {/* Header */}
        <div
          className="px-4 py-3 border-b flex items-center justify-between"
          style={{ borderColor: "var(--border)" }}
        >
          <div className="flex items-center gap-2">
            <Route
              className="w-4 h-4"
              strokeWidth={1.75}
              style={{ color: "var(--primary-text)" }}
              aria-hidden="true"
            />
            <h2 className="text-sm font-semibold">GPS Track Synchronizer (GPX / KML / FIT / NMEA)</h2>
          </div>
          <button
            type="button"
            onClick={() => setOpen(false)}
            aria-label="Close GPX sync dialog"
            className="p-1 rounded hover:bg-[var(--hover)]"
            style={{ color: "var(--muted)" }}
          >
            <X className="w-4 h-4" strokeWidth={2} aria-hidden="true" />
          </button>
        </div>

        {/* Body */}
        <div className="p-4 space-y-4 overflow-y-auto">
          {/* Loaded tracks strip */}
          <div
            className="p-3 rounded border flex items-center justify-between gap-3"
            style={{ backgroundColor: "var(--bg)", borderColor: "var(--border-subtle)" }}
          >
            <div className="min-w-0">
              <div className="text-xs font-semibold">
                {tracks.length} GPS track file(s) loaded
              </div>
              <div className="text-[11px] font-mono-num truncate" style={{ color: "var(--muted)" }}>
                {tracks.length > 0
                  ? `${tracks.reduce((a, t) => a + t.point_count, 0).toLocaleString()} sorted track points · O(log N) parallel matcher`
                  : "Load .gpx, .kml, .fit, or .nmea files to match photo timestamps"}
              </div>
            </div>
            <button
              type="button"
              onClick={() => void pickAndLoadTracks()}
              className="inline-flex items-center gap-1.5 px-2.5 py-1.5 rounded text-xs font-medium border grs-transition hover:bg-[var(--hover)] shrink-0"
              style={{
                backgroundColor: "var(--elevated)",
                borderColor: "var(--border)",
                color: "var(--fg)",
              }}
            >
              <FolderOpen className="w-3.5 h-3.5" strokeWidth={1.75} aria-hidden="true" />
              <span>Load Track File(s)</span>
            </button>
          </div>

          {/* Scope & Timing Options */}
          <div className="grid grid-cols-1 sm:grid-cols-3 gap-3">
            <label className="block">
              <span className="block text-[11px] mb-1" style={{ color: "var(--muted)" }}>
                Camera Clock Drift (secs)
              </span>
              <input
                type="number"
                value={clockOffsetSecs}
                onChange={(e) => setClockOffsetSecs(Number.parseInt(e.target.value, 10) || 0)}
                className="w-full px-2.5 py-1.5 rounded text-xs font-mono-num border"
                style={{
                  backgroundColor: "var(--bg)",
                  borderColor: "var(--border)",
                  color: "var(--fg)",
                }}
              />
            </label>

            <label className="block">
              <span className="block text-[11px] mb-1" style={{ color: "var(--muted)" }}>
                Timezone Offset (mins)
              </span>
              <input
                type="number"
                step={30}
                value={tzOffsetMins}
                onChange={(e) => setTzOffsetMins(Number.parseInt(e.target.value, 10) || 0)}
                className="w-full px-2.5 py-1.5 rounded text-xs font-mono-num border"
                style={{
                  backgroundColor: "var(--bg)",
                  borderColor: "var(--border)",
                  color: "var(--fg)",
                }}
              />
            </label>

            <label className="block">
              <span className="block text-[11px] mb-1" style={{ color: "var(--muted)" }}>
                Max Time Gap (secs)
              </span>
              <input
                type="number"
                min={1}
                value={maxDiffSecs}
                onChange={(e) =>
                  setMaxDiffSecs(Math.max(1, Number.parseInt(e.target.value, 10) || 300))
                }
                className="w-full px-2.5 py-1.5 rounded text-xs font-mono-num border"
                style={{
                  backgroundColor: "var(--bg)",
                  borderColor: "var(--border)",
                  color: "var(--fg)",
                }}
              />
            </label>
          </div>

          <div className="flex flex-wrap items-center justify-between gap-3 text-xs">
            <div className="flex flex-wrap items-center gap-4">
              <label className="inline-flex items-center gap-1.5 cursor-pointer">
                <input
                  type="checkbox"
                  checked={interpolate}
                  onChange={(e) => setInterpolate(e.target.checked)}
                />
                <span>Interpolate (Linear / SLERP)</span>
              </label>

              <label className="inline-flex items-center gap-1.5 cursor-pointer">
                <input
                  type="checkbox"
                  checked={computeHeading}
                  onChange={(e) => setComputeHeading(e.target.checked)}
                />
                <span>Compute Azimuth Heading</span>
              </label>

              <label className="inline-flex items-center gap-1.5 cursor-pointer">
                <input
                  type="checkbox"
                  checked={pastOnly}
                  onChange={(e) => setPastOnly(e.target.checked)}
                />
                <span>Past points only</span>
              </label>
            </div>

            <div
              role="group"
              aria-label="Sync target scope"
              className="inline-flex rounded border overflow-hidden"
              style={{ borderColor: "var(--border)", backgroundColor: "var(--bg)" }}
            >
              <button
                type="button"
                onClick={() => setScope("all")}
                aria-pressed={scope === "all"}
                className="px-2 py-1 text-[11px] font-medium"
                style={{
                  backgroundColor: scope === "all" ? "var(--elevated)" : "transparent",
                  color: scope === "all" ? "var(--fg)" : "var(--muted)",
                }}
              >
                All ({effectivePhotos.length})
              </button>
              <button
                type="button"
                disabled={selectedPaths.length === 0}
                onClick={() => setScope("selected")}
                aria-pressed={scope === "selected"}
                className="px-2 py-1 text-[11px] font-medium border-l"
                style={{
                  borderColor: "var(--border)",
                  backgroundColor: scope === "selected" ? "var(--elevated)" : "transparent",
                  color: scope === "selected" ? "var(--fg)" : "var(--muted)",
                }}
              >
                Selected ({selectedPaths.length})
              </button>
            </div>
          </div>

          {/* Live Match Preview Table */}
          <div
            className="rounded border overflow-hidden"
            style={{ borderColor: "var(--border-subtle)", backgroundColor: "var(--bg)" }}
          >
            <div
              className="px-3 py-1.5 border-b flex items-center justify-between text-xs"
              style={{ backgroundColor: "var(--elevated)", borderColor: "var(--border-subtle)" }}
            >
              <span className="font-medium">
                Live Match Preview:{" "}
                <strong className="font-mono-num" style={{ color: "var(--tagged)" }}>
                  {matches.length}
                </strong>{" "}
                / {targetPhotos.length} photo(s) matched
              </span>
              {computing && (
                <Loader2 className="w-3.5 h-3.5 animate-spin" style={{ color: "var(--primary-text)" }} />
              )}
            </div>

            <div className="max-h-52 overflow-y-auto divide-y" style={{ borderColor: "var(--border-subtle)" }}>
              {matches.map((m) => (
                <div
                  key={m.photo_path}
                  className="grid grid-cols-[1.2fr_1.4fr_72px_84px_64px] gap-2 px-3 py-1.5 text-[11px] font-mono-num items-center"
                >
                  <span className="truncate font-sans font-medium">
                    {m.photo_path.split(/[\\/]/).pop()}
                  </span>
                  <span style={{ color: "var(--tagged)" }}>{formatCoordPair(m.lat, m.lon, 5)}</span>
                  <span style={{ color: "var(--muted)" }}>{formatAltitude(m.altitude_m)}</span>
                  <span style={{ color: "var(--primary-text)" }}>{formatHeading(m.heading_deg)}</span>
                  <span className="text-right" style={{ color: "var(--muted)" }}>
                    {m.interpolated ? "interp" : `${m.time_diff_secs.toFixed(0)}s`}
                  </span>
                </div>
              ))}
              {matches.length === 0 && (
                <div className="px-3 py-6 text-center text-xs" style={{ color: "var(--muted)" }}>
                  No timestamp matches within ±{maxDiffSecs}s. Try adjusting timezone or clock drift
                  offset.
                </div>
              )}
            </div>
          </div>
        </div>

        {/* Footer */}
        <div
          className="px-4 py-3 border-t flex items-center justify-end gap-2"
          style={{ borderColor: "var(--border)", backgroundColor: "var(--elevated)" }}
        >
          <button
            type="button"
            onClick={() => setOpen(false)}
            className="px-3 py-1.5 rounded text-xs font-medium border grs-transition hover:bg-[var(--hover)]"
            style={{
              backgroundColor: "var(--surface)",
              borderColor: "var(--border)",
              color: "var(--fg)",
            }}
          >
            Cancel
          </button>
          <button
            type="button"
            onClick={handleApply}
            disabled={matches.length === 0}
            className="inline-flex items-center gap-1.5 px-3.5 py-1.5 rounded text-xs font-semibold grs-transition"
            style={{
              backgroundColor: "var(--primary)",
              color: "var(--on-primary)",
            }}
          >
            <Check className="w-3.5 h-3.5" strokeWidth={2} aria-hidden="true" />
            <span>Apply {matches.length} Match(es)</span>
          </button>
        </div>
      </div>
    </div>
  );
};
