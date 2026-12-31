import React, { useMemo } from "react";
import { Activity, ChevronDown, ChevronUp, Cpu, HardDrive, MapPin, Zap } from "lucide-react";
import { getEffectivePhotos, useAppStore } from "../store/useAppStore";

export const TelemetryBar: React.FC = () => {
  const photos = useAppStore((s) => s.photos);
  const dirtyPatches = useAppStore((s) => s.dirtyPatches);
  const selectedPaths = useAppStore((s) => s.selectedPaths);
  const telemetry = useAppStore((s) => s.telemetry);
  const scanProgress = useAppStore((s) => s.scanProgress);
  const showTelemetryDrawer = useAppStore((s) => s.showTelemetryDrawer);
  const setShowTelemetryDrawer = useAppStore((s) => s.setShowTelemetryDrawer);

  const { totalCount, taggedCount, dirtyCount } = useMemo(() => {
    const eff = getEffectivePhotos(photos, dirtyPatches);
    let tagged = 0;
    for (const p of eff) {
      if (p.geo != null) tagged++;
    }
    return {
      totalCount: eff.length,
      taggedCount: tagged,
      dirtyCount: Object.keys(dirtyPatches).length,
    };
  }, [photos, dirtyPatches]);

  return (
    <footer
      aria-label="Workspace telemetry and status bar"
      className="h-7 px-3 border-t flex items-center justify-between gap-3 text-[11px] select-none shrink-0"
      style={{
        backgroundColor: "var(--surface)",
        borderColor: "var(--border)",
        color: "var(--muted)",
      }}
    >
      {/* Left: Catalog counts */}
      <div className="flex items-center gap-3 min-w-0">
        {scanProgress ? (
          <span className="font-mono-num truncate" style={{ color: "var(--primary-text)" }}>
            Scanning {scanProgress.scanned}/{scanProgress.total || "?"} · {scanProgress.current_file}
          </span>
        ) : (
          <>
            <span className="font-mono-num" style={{ color: "var(--fg)" }}>
              {totalCount.toLocaleString()} items
            </span>
            <span className="inline-flex items-center gap-1 font-mono-num" style={{ color: "var(--tagged)" }}>
              <MapPin className="w-3 h-3" strokeWidth={2} aria-hidden="true" />
              {taggedCount.toLocaleString()} tagged
            </span>
            {selectedPaths.length > 0 && (
              <span className="font-mono-num">{selectedPaths.length} selected</span>
            )}
            {dirtyCount > 0 && (
              <span className="font-mono-num font-medium" style={{ color: "var(--dirty)" }}>
                {dirtyCount} unsaved
              </span>
            )}
          </>
        )}
      </div>

      {/* Right: Engine performance counters */}
      <div className="flex items-center gap-3 shrink-0">
        <span className="hidden md:inline-flex items-center gap-1 font-mono-num" title="Last folder scan time">
          <Zap className="w-3 h-3" strokeWidth={1.75} aria-hidden="true" />
          Scan {telemetry.scan_ms}ms
        </span>

        <span className="hidden lg:inline-flex items-center gap-1 font-mono-num" title="Thumbnail RAM + redb cache hit rate">
          <HardDrive className="w-3 h-3" strokeWidth={1.75} aria-hidden="true" />
          Cache {telemetry.thumb_cache_hit_rate_pct.toFixed(0)}%
        </span>

        {telemetry.last_save_files > 0 && (
          <span className="hidden xl:inline-flex items-center gap-1 font-mono-num" title="Last batch save throughput">
            Save {telemetry.last_save_files_per_sec.toLocaleString()} f/s
          </span>
        )}

        <span className="hidden sm:inline-flex items-center gap-1 font-mono-num" title="Worker threads">
          <Cpu className="w-3 h-3" strokeWidth={1.75} aria-hidden="true" />
          {telemetry.threads}T
        </span>

        <span
          className="px-1.5 py-0.2 rounded text-[10px] font-mono-num uppercase"
          style={{
            backgroundColor: telemetry.runtime === "tauri" ? "var(--tagged-bg)" : "var(--primary-bg)",
            color: telemetry.runtime === "tauri" ? "var(--tagged)" : "var(--primary-text)",
          }}
        >
          {telemetry.runtime === "tauri" ? "NATIVE" : "PREVIEW"}
        </span>

        <button
          type="button"
          onClick={() => setShowTelemetryDrawer(!showTelemetryDrawer)}
          aria-expanded={showTelemetryDrawer}
          className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded grs-transition hover:bg-[var(--hover)]"
          style={{ color: showTelemetryDrawer ? "var(--primary-text)" : "var(--fg)" }}
        >
          <Activity className="w-3 h-3" strokeWidth={1.75} aria-hidden="true" />
          <span className="hidden sm:inline">Diagnostics</span>
          {showTelemetryDrawer ? (
            <ChevronDown className="w-3 h-3" strokeWidth={1.75} aria-hidden="true" />
          ) : (
            <ChevronUp className="w-3 h-3" strokeWidth={1.75} aria-hidden="true" />
          )}
        </button>
      </div>
    </footer>
  );
};
