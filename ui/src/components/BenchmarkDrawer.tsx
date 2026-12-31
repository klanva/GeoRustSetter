import React from "react";
import { Activity, Cpu, Database, Flame, Globe, HardDrive, Trash2, X, Zap } from "lucide-react";
import { formatFileSize } from "../lib/format";
import { useAppStore } from "../store/useAppStore";

export const BenchmarkDrawer: React.FC = () => {
  const show = useAppStore((s) => s.showTelemetryDrawer);
  const setShow = useAppStore((s) => s.setShowTelemetryDrawer);
  const telemetry = useAppStore((s) => s.telemetry);
  const writePolicy = useAppStore((s) => s.writePolicy);
  const clearCache = useAppStore((s) => s.clearCache);
  const prewarmCurrentFolder = useAppStore((s) => s.prewarmCurrentFolder);
  const refreshTelemetry = useAppStore((s) => s.refreshTelemetry);
  const photos = useAppStore((s) => s.photos);

  if (!show) return null;

  return (
    <section
      aria-label="Live performance diagnostics"
      className="border-t px-4 py-3 shrink-0"
      style={{
        backgroundColor: "var(--elevated)",
        borderColor: "var(--border)",
      }}
    >
      <div className="flex items-center justify-between mb-2.5">
        <div className="flex items-center gap-2">
          <Activity
            className="w-4 h-4"
            strokeWidth={1.75}
            style={{ color: "var(--primary-text)" }}
            aria-hidden="true"
          />
          <h3 className="text-xs font-semibold tracking-tight">
            Engine Performance Telemetry & Cache Controls
          </h3>
          <span
            className="text-[10px] font-mono-num px-1.5 py-0.5 rounded"
            style={{ backgroundColor: "var(--surface)", color: "var(--muted)" }}
          >
            {telemetry.threads} logical threads · AVX2 SIMD · Async URI Protocols
          </span>
        </div>

        <div className="flex items-center gap-1.5">
          <button
            type="button"
            onClick={() => void prewarmCurrentFolder()}
            disabled={photos.length === 0}
            className="inline-flex items-center gap-1 px-2 py-1 rounded text-[11px] font-medium border grs-transition hover:bg-[var(--hover)]"
            style={{
              backgroundColor: "var(--surface)",
              borderColor: "var(--border)",
              color: "var(--fg)",
            }}
          >
            <Flame className="w-3 h-3" strokeWidth={1.75} aria-hidden="true" />
            <span>Prewarm Thumbs</span>
          </button>

          <button
            type="button"
            onClick={() => void clearCache()}
            className="inline-flex items-center gap-1 px-2 py-1 rounded text-[11px] font-medium border grs-transition hover:bg-[var(--hover)]"
            style={{
              backgroundColor: "var(--surface)",
              borderColor: "var(--border)",
              color: "var(--fg)",
            }}
          >
            <Trash2 className="w-3 h-3" strokeWidth={1.75} aria-hidden="true" />
            <span>Clear Cache</span>
          </button>

          <button
            type="button"
            onClick={() => void refreshTelemetry()}
            className="px-2 py-1 rounded text-[11px] font-medium border grs-transition hover:bg-[var(--hover)]"
            style={{
              backgroundColor: "var(--surface)",
              borderColor: "var(--border)",
              color: "var(--muted)",
            }}
          >
            Refresh
          </button>

          <button
            type="button"
            onClick={() => setShow(false)}
            aria-label="Close telemetry drawer"
            className="p-1 rounded grs-transition hover:bg-[var(--hover)]"
            style={{ color: "var(--muted)" }}
          >
            <X className="w-3.5 h-3.5" strokeWidth={1.75} aria-hidden="true" />
          </button>
        </div>
      </div>

      <div className="grid grid-cols-2 lg:grid-cols-5 gap-2">
        <div
          className="rounded p-2.5 border"
          style={{ backgroundColor: "var(--surface)", borderColor: "var(--border-subtle)" }}
        >
          <div className="flex items-center gap-1.5 text-[11px] mb-1" style={{ color: "var(--muted)" }}>
            <Zap className="w-3.5 h-3.5" strokeWidth={1.75} aria-hidden="true" />
            <span>Header Scan</span>
          </div>
          <div className="font-mono-num text-sm font-semibold">
            {telemetry.scan_ms} ms
          </div>
          <div className="font-mono-num text-[11px]" style={{ color: "var(--muted)" }}>
            {telemetry.scan_files_per_sec.toLocaleString()} files/s
          </div>
        </div>

        <div
          className="rounded p-2.5 border"
          style={{ backgroundColor: "var(--surface)", borderColor: "var(--border-subtle)" }}
        >
          <div className="flex items-center gap-1.5 text-[11px] mb-1" style={{ color: "var(--muted)" }}>
            <HardDrive className="w-3.5 h-3.5" strokeWidth={1.75} aria-hidden="true" />
            <span>Thumb Cache (RAM + redb)</span>
          </div>
          <div className="font-mono-num text-sm font-semibold" style={{ color: "var(--tagged)" }}>
            {telemetry.thumb_cache_hit_rate_pct.toFixed(1)}% hit
          </div>
          <div className="font-mono-num text-[11px]" style={{ color: "var(--muted)" }}>
            {telemetry.thumb_cache_entries.toLocaleString()} items ·{" "}
            {formatFileSize(telemetry.thumb_cache_bytes)}
          </div>
        </div>

        <div
          className="rounded p-2.5 border"
          style={{ backgroundColor: "var(--surface)", borderColor: "var(--border-subtle)" }}
        >
          <div className="flex items-center gap-1.5 text-[11px] mb-1" style={{ color: "var(--muted)" }}>
            <Cpu className="w-3.5 h-3.5" strokeWidth={1.75} aria-hidden="true" />
            <span>Batch Save</span>
          </div>
          <div className="font-mono-num text-sm font-semibold">
            {telemetry.last_save_files > 0
              ? `${telemetry.last_save_files_per_sec.toLocaleString()} files/s`
              : "Idle"}
          </div>
          <div className="font-mono-num text-[11px]" style={{ color: "var(--muted)" }}>
            {telemetry.last_save_files > 0
              ? `${telemetry.last_save_files} files in ${telemetry.last_save_ms} ms (${formatFileSize(telemetry.last_save_bytes)})`
              : `${writePolicy.raw_mode === "xmp_sidecar" ? "RAW→XMP" : "ExifTool"} · ${writePolicy.jpeg_mode}`}
          </div>
        </div>

        <div
          className="rounded p-2.5 border"
          style={{ backgroundColor: "var(--surface)", borderColor: "var(--border-subtle)" }}
        >
          <div className="flex items-center gap-1.5 text-[11px] mb-1" style={{ color: "var(--muted)" }}>
            <Globe className="w-3.5 h-3.5" strokeWidth={1.75} aria-hidden="true" />
            <span>Offline Geocoder</span>
          </div>
          <div className="font-mono-num text-sm font-semibold">
            {telemetry.geocoder_places_loaded.toLocaleString()} cities
          </div>
          <div className="font-mono-num text-[11px]" style={{ color: "var(--muted)" }}>
            KD-Tree ECEF · ~{telemetry.geocoder_avg_us.toFixed(2)} µs/query
          </div>
        </div>

        <div
          className="rounded p-2.5 border"
          style={{ backgroundColor: "var(--surface)", borderColor: "var(--border-subtle)" }}
        >
          <div className="flex items-center gap-1.5 text-[11px] mb-1" style={{ color: "var(--muted)" }}>
            <Database className="w-3.5 h-3.5" strokeWidth={1.75} aria-hidden="true" />
            <span>SQLite WAL + R-Tree</span>
          </div>
          <div className="font-mono-num text-sm font-semibold">
            {telemetry.catalog_indexed_photos.toLocaleString()} rows
          </div>
          <div className="font-mono-num text-[11px]" style={{ color: "var(--muted)" }}>
            RAM {telemetry.thumb_cache_hits_ram} · Disk {telemetry.thumb_cache_hits_disk}
          </div>
        </div>
      </div>
    </section>
  );
};
