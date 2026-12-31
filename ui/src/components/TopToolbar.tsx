import React, { useEffect, useMemo, useRef, useState } from "react";
import {
  Activity,
  Clock,
  Compass,
  Download,
  FileImage,
  FolderOpen,
  FolderTree,
  GitCompareArrows,
  Globe,
  LayoutGrid,
  Loader2,
  Palette,
  PanelLeft,
  PanelRight,
  Redo2,
  RefreshCw,
  Route,
  Save,
  Table2,
  Undo2,
} from "lucide-react";
import { getEffectivePhotos, useAppStore, type MediaTypeQuickFilter } from "../store/useAppStore";
import { isRawFormat, isVideoFormat, type ExportFormat } from "../types/models";

export const TopToolbar: React.FC = () => {
  const folderPath = useAppStore((s) => s.folderPath);
  const setFolderPath = useAppStore((s) => s.setFolderPath);
  const recursive = useAppStore((s) => s.recursive);
  const toggleRecursive = useAppStore((s) => s.toggleRecursive);
  const pickAndScanFolder = useAppStore((s) => s.pickAndScanFolder);
  const pickAndOpenFiles = useAppStore((s) => s.pickAndOpenFiles);
  const scanCurrentFolder = useAppStore((s) => s.scanCurrentFolder);
  const isScanning = useAppStore((s) => s.isScanning);
  const isSaving = useAppStore((s) => s.isSaving);
  const photos = useAppStore((s) => s.photos);
  const dirtyPatches = useAppStore((s) => s.dirtyPatches);
  const undoStack = useAppStore((s) => s.undoStack);
  const redoStack = useAppStore((s) => s.redoStack);
  const savedUndoCount = useAppStore((s) => s.savedUndoCount);
  const savedRedoCount = useAppStore((s) => s.savedRedoCount);
  const writePolicy = useAppStore((s) => s.writePolicy);
  const setWritePolicy = useAppStore((s) => s.setWritePolicy);

  const gpsFilter = useAppStore((s) => s.gpsFilter);
  const setGpsFilter = useAppStore((s) => s.setGpsFilter);
  const mediaQuickFilter = useAppStore((s) => s.mediaQuickFilter);
  const setMediaQuickFilter = useAppStore((s) => s.setMediaQuickFilter);

  const viewMode = useAppStore((s) => s.viewMode);
  const setViewMode = useAppStore((s) => s.setViewMode);
  const thumbSize = useAppStore((s) => s.thumbSize);
  const setThumbSize = useAppStore((s) => s.setThumbSize);

  const showSidebar = useAppStore((s) => s.showSidebar);
  const setShowSidebar = useAppStore((s) => s.setShowSidebar);
  const showInspector = useAppStore((s) => s.showInspector);
  const setShowInspector = useAppStore((s) => s.setShowInspector);
  const showTelemetryDrawer = useAppStore((s) => s.showTelemetryDrawer);
  const setShowTelemetryDrawer = useAppStore((s) => s.setShowTelemetryDrawer);
  const setShowThemeModal = useAppStore((s) => s.setShowThemeModal);
  const setShowGpxDialog = useAppStore((s) => s.setShowGpxDialog);

  const reverseGeocodeTarget = useAppStore((s) => s.reverseGeocodeTarget);
  const runBuddySync = useAppStore((s) => s.runBuddySync);
  const runExport = useAppStore((s) => s.runExport);
  const undo = useAppStore((s) => s.undo);
  const redo = useAppStore((s) => s.redo);
  const saveDirty = useAppStore((s) => s.saveDirty);

  const [exportOpen, setExportOpen] = useState(false);
  const exportRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    const onDocClick = (e: MouseEvent) => {
      if (exportRef.current && !exportRef.current.contains(e.target as Node)) {
        setExportOpen(false);
      }
    };
    document.addEventListener("mousedown", onDocClick);
    return () => document.removeEventListener("mousedown", onDocClick);
  }, []);

  // P1-9: memoize counts so unrelated store updates never rescan 50k items
  const { totalCount, taggedCount, untaggedCount, jpegCount, pngCount, mp4Count, rawCount, dirtyCount } =
    useMemo(() => {
      const eff = getEffectivePhotos(photos, dirtyPatches);
      let tagged = 0;
      let jpeg = 0;
      let png = 0;
      let mp4 = 0;
      let raw = 0;
      for (const p of eff) {
        if (p.geo != null) tagged++;
        if (p.format === "jpeg") jpeg++;
        else if (p.format === "png") png++;
        else if (isVideoFormat(p.format)) mp4++;
        else if (isRawFormat(p.format)) raw++;
      }
      return {
        totalCount: eff.length,
        taggedCount: tagged,
        untaggedCount: eff.length - tagged,
        jpegCount: jpeg,
        pngCount: png,
        mp4Count: mp4,
        rawCount: raw,
        dirtyCount: Object.keys(dirtyPatches).length,
      };
    }, [photos, dirtyPatches]);

  const canUndo = undoStack.length > 0 || savedUndoCount > 0;
  const canRedo = redoStack.length > 0 || savedRedoCount > 0;

  const handleFolderSubmit = (e: React.FormEvent) => {
    e.preventDefault();
    void scanCurrentFolder(folderPath, recursive);
  };

  const handleExport = (fmt: ExportFormat) => {
    setExportOpen(false);
    void runExport(fmt);
  };

  return (
    <header
      className="flex flex-wrap items-center gap-2 px-2.5 py-1.5 border-b select-none shrink-0"
      style={{
        backgroundColor: "var(--surface)",
        borderColor: "var(--border)",
      }}
    >
      {/* Brand + Sidebar toggle */}
      <div className="flex items-center gap-1.5 pr-1 border-r" style={{ borderColor: "var(--border)" }}>
        <button
          type="button"
          onClick={() => setShowSidebar(!showSidebar)}
          aria-label={showSidebar ? "Hide sidebar" : "Show sidebar"}
          aria-pressed={showSidebar}
          title="Toggle Sidebar"
          className="p-1.5 rounded grs-transition hover:bg-[var(--hover)]"
          style={{ color: showSidebar ? "var(--fg)" : "var(--muted)" }}
        >
          <PanelLeft className="w-4 h-4" strokeWidth={1.75} aria-hidden="true" />
        </button>

        <div className="flex items-center gap-1.5 pr-1">
          <div
            className="w-6 h-6 rounded flex items-center justify-center shrink-0"
            style={{ backgroundColor: "var(--primary)", color: "var(--on-primary)" }}
          >
            <Compass className="w-3.5 h-3.5" strokeWidth={2.2} aria-hidden="true" />
          </div>
          <span className="font-semibold text-[13px] tracking-tight whitespace-nowrap">
            GeoRustSetter
          </span>
        </div>
      </div>

      {/* Folder Open + Select Files (JPEG/PNG/MP4/RAW) + Manual Path Input + Flat Mode */}
      <form onSubmit={handleFolderSubmit} className="flex items-center gap-1 min-w-[260px] max-w-[400px] flex-1">
        <button
          type="button"
          onClick={() => void pickAndScanFolder()}
          className="inline-flex items-center gap-1 px-2 py-1 rounded text-xs font-medium border grs-transition shrink-0 hover:bg-[var(--hover)]"
          style={{
            backgroundColor: "var(--elevated)",
            borderColor: "var(--border)",
            color: "var(--fg)",
          }}
          title="Open Photo Folder"
        >
          <FolderOpen className="w-3.5 h-3.5" strokeWidth={1.75} aria-hidden="true" />
          <span>Folder</span>
        </button>

        <button
          type="button"
          onClick={() => void pickAndOpenFiles()}
          className="inline-flex items-center gap-1 px-2 py-1 rounded text-xs font-medium border grs-transition shrink-0 hover:bg-[var(--hover)]"
          style={{
            backgroundColor: "var(--elevated)",
            borderColor: "var(--border)",
            color: "var(--fg)",
          }}
          title="Select specific JPEG, PNG, MP4, or RAW files"
        >
          <FileImage className="w-3.5 h-3.5" strokeWidth={1.75} aria-hidden="true" />
          <span>Select Files</span>
        </button>

        <div className="relative flex-1 min-w-[120px]">
          <input
            type="text"
            value={folderPath}
            onChange={(e) => setFolderPath(e.target.value)}
            placeholder="Paste folder path and press Enter..."
            aria-label="Photo folder path"
            className="w-full px-2 py-1 pr-7 rounded text-xs font-mono-num border grs-transition"
            style={{
              backgroundColor: "var(--bg)",
              borderColor: "var(--border)",
              color: "var(--fg)",
            }}
          />
          <button
            type="submit"
            disabled={isScanning}
            aria-label="Rescan folder"
            title="Scan / Refresh folder"
            className="absolute right-1 top-1/2 -translate-y-1/2 p-1 rounded grs-transition hover:bg-[var(--hover)]"
            style={{ color: "var(--muted)" }}
          >
            {isScanning ? (
              <Loader2 className="w-3.5 h-3.5 animate-spin" strokeWidth={1.75} aria-hidden="true" />
            ) : (
              <RefreshCw className="w-3.5 h-3.5" strokeWidth={1.75} aria-hidden="true" />
            )}
          </button>
        </div>

        <button
          type="button"
          onClick={toggleRecursive}
          aria-pressed={recursive}
          title="Flat Mode: include all nested subfolders recursively"
          className="inline-flex items-center gap-1 px-2 py-1 rounded text-xs font-medium border grs-transition shrink-0"
          style={{
            backgroundColor: recursive ? "var(--primary-bg)" : "var(--elevated)",
            borderColor: recursive ? "var(--primary)" : "var(--border)",
            color: recursive ? "var(--primary-text)" : "var(--muted)",
          }}
        >
          <FolderTree className="w-3.5 h-3.5" strokeWidth={1.75} aria-hidden="true" />
          <span className="hidden xl:inline">Flat</span>
        </button>
      </form>

      {/* Quick Filter Chips (GPS + JPEG / PNG / MP4 / RAW) */}
      <div
        role="group"
        aria-label="Quick photo and format filters"
        className="flex items-center gap-1 px-1 border-l border-r"
        style={{ borderColor: "var(--border)" }}
      >
        {(
          [
            { id: "all", label: "All", count: totalCount },
            { id: "untagged", label: "Untagged", count: untaggedCount },
            { id: "tagged", label: "Tagged", count: taggedCount },
          ] as const
        ).map((chip) => {
          const active = gpsFilter === chip.id && mediaQuickFilter === "all";
          return (
            <button
              key={chip.id}
              type="button"
              onClick={() => {
                setGpsFilter(chip.id);
                if (chip.id === "all") setMediaQuickFilter("all");
              }}
              aria-pressed={active}
              className="inline-flex items-center gap-1 px-2 py-1 rounded text-xs font-medium grs-transition whitespace-nowrap"
              style={{
                backgroundColor: active ? "var(--primary-bg)" : "transparent",
                color: active ? "var(--primary-text)" : "var(--muted)",
                border: active ? "1px solid var(--primary)" : "1px solid transparent",
              }}
            >
              {chip.id === "tagged" && (
                <span
                  className="w-1.5 h-1.5 rounded-full shrink-0"
                  style={{ backgroundColor: "var(--tagged)" }}
                  aria-hidden="true"
                />
              )}
              <span>{chip.label}</span>
              <span className="font-mono-num text-[11px] opacity-80">{chip.count}</span>
            </button>
          );
        })}

        {(
          [
            { id: "jpeg", label: "JPEG", count: jpegCount },
            { id: "png", label: "PNG", count: pngCount },
            { id: "mp4", label: "MP4", count: mp4Count },
            { id: "raw", label: "RAW", count: rawCount },
          ] as Array<{ id: Exclude<MediaTypeQuickFilter, "all">; label: string; count: number }>
        ).map((fmtChip) => {
          const active = mediaQuickFilter === fmtChip.id;
          return (
            <button
              key={fmtChip.id}
              type="button"
              onClick={() => setMediaQuickFilter(active ? "all" : fmtChip.id)}
              aria-pressed={active}
              className="hidden 2xl:inline-flex items-center gap-1 px-1.5 py-1 rounded text-[11px] font-medium grs-transition whitespace-nowrap"
              style={{
                backgroundColor: active
                  ? fmtChip.id === "raw"
                    ? "var(--dirty-bg)"
                    : "var(--primary-bg)"
                  : "transparent",
                color: active
                  ? fmtChip.id === "raw"
                    ? "var(--dirty)"
                    : "var(--primary-text)"
                  : "var(--muted)",
                border: active
                  ? `1px solid ${fmtChip.id === "raw" ? "var(--dirty)" : "var(--primary)"}`
                  : "1px solid transparent",
              }}
            >
              <span>{fmtChip.label}</span>
              <span className="font-mono-num text-[10px] opacity-80">{fmtChip.count}</span>
            </button>
          );
        })}
      </div>

      {/* View Switcher + Density */}
      <div className="flex items-center gap-1">
        <div
          role="group"
          aria-label="View mode"
          className="inline-flex rounded border overflow-hidden"
          style={{ borderColor: "var(--border)", backgroundColor: "var(--bg)" }}
        >
          <button
            type="button"
            onClick={() => setViewMode("grid")}
            aria-label="Thumbnail grid view"
            aria-pressed={viewMode === "grid"}
            title="Thumbnail Grid View"
            className="p-1.5 grs-transition"
            style={{
              backgroundColor: viewMode === "grid" ? "var(--elevated)" : "transparent",
              color: viewMode === "grid" ? "var(--fg)" : "var(--muted)",
            }}
          >
            <LayoutGrid className="w-3.5 h-3.5" strokeWidth={1.75} aria-hidden="true" />
          </button>
          <button
            type="button"
            onClick={() => setViewMode("table")}
            aria-label="Details table view"
            aria-pressed={viewMode === "table"}
            title="Details Table View"
            className="p-1.5 grs-transition"
            style={{
              backgroundColor: viewMode === "table" ? "var(--elevated)" : "transparent",
              color: viewMode === "table" ? "var(--fg)" : "var(--muted)",
            }}
          >
            <Table2 className="w-3.5 h-3.5" strokeWidth={1.75} aria-hidden="true" />
          </button>
        </div>

        {viewMode === "grid" && (
          <div
            role="group"
            aria-label="Thumbnail size"
            className="hidden 2xl:inline-flex rounded border overflow-hidden"
            style={{ borderColor: "var(--border)", backgroundColor: "var(--bg)" }}
          >
            {(["sm", "md", "lg"] as const).map((sz) => (
              <button
                key={sz}
                type="button"
                onClick={() => setThumbSize(sz)}
                aria-pressed={thumbSize === sz}
                title={`Thumbnail size: ${sz.toUpperCase()}`}
                className="px-1.5 py-1 text-[10px] font-mono-num uppercase grs-transition"
                style={{
                  backgroundColor: thumbSize === sz ? "var(--elevated)" : "transparent",
                  color: thumbSize === sz ? "var(--fg)" : "var(--muted)",
                }}
              >
                {sz}
              </button>
            ))}
          </div>
        )}
      </div>

      {/* Workflow Actions */}
      <div className="flex items-center gap-1 ml-auto">
        <button
          type="button"
          onClick={() => setShowGpxDialog(true)}
          className="inline-flex items-center gap-1.5 px-2 py-1 rounded text-xs font-medium border grs-transition hover:bg-[var(--hover)]"
          style={{
            backgroundColor: "var(--elevated)",
            borderColor: "var(--border)",
            color: "var(--fg)",
          }}
          title="Synchronize photos with GPX / KML / FIT / NMEA tracks"
        >
          <Route className="w-3.5 h-3.5" strokeWidth={1.75} aria-hidden="true" />
          <span className="hidden lg:inline">GPX Sync</span>
        </button>

        <button
          type="button"
          onClick={() => void reverseGeocodeTarget()}
          className="inline-flex items-center gap-1.5 px-2 py-1 rounded text-xs font-medium border grs-transition hover:bg-[var(--hover)]"
          style={{
            backgroundColor: "var(--elevated)",
            borderColor: "var(--border)",
            color: "var(--fg)",
          }}
          title="Offline Reverse Geocode selected or tagged photos (<1 µs/photo)"
        >
          <Globe className="w-3.5 h-3.5" strokeWidth={1.75} aria-hidden="true" />
          <span className="hidden lg:inline">Geocode</span>
        </button>

        <button
          type="button"
          onClick={() => void runBuddySync()}
          className="inline-flex items-center gap-1.5 px-2 py-1 rounded text-xs font-medium border grs-transition hover:bg-[var(--hover)]"
          style={{
            backgroundColor: "var(--elevated)",
            borderColor: "var(--border)",
            color: "var(--fg)",
          }}
          title="Sync metadata between paired RAW and JPEG buddy files"
        >
          <GitCompareArrows className="w-3.5 h-3.5" strokeWidth={1.75} aria-hidden="true" />
          <span className="hidden xl:inline">Buddy Sync</span>
        </button>

        {/* Export dropdown */}
        <div className="relative" ref={exportRef}>
          <button
            type="button"
            onClick={() => setExportOpen((o) => !o)}
            aria-label="Export geotagged photos"
            aria-expanded={exportOpen}
            title="Export GPX / KML / CSV"
            className="p-1.5 rounded border grs-transition hover:bg-[var(--hover)]"
            style={{
              backgroundColor: "var(--elevated)",
              borderColor: "var(--border)",
              color: "var(--fg)",
            }}
          >
            <Download className="w-3.5 h-3.5" strokeWidth={1.75} aria-hidden="true" />
          </button>
          {exportOpen && (
            <div
              role="menu"
              className="absolute right-0 mt-1 w-36 rounded-md border py-1 z-50"
              style={{
                backgroundColor: "var(--surface)",
                borderColor: "var(--border)",
                boxShadow: "var(--shadow-md)",
              }}
            >
              {(["gpx", "kml", "csv"] as const).map((fmt) => (
                <button
                  key={fmt}
                  type="button"
                  role="menuitem"
                  onClick={() => handleExport(fmt)}
                  className="w-full text-left px-3 py-1.5 text-xs grs-transition hover:bg-[var(--hover)] flex items-center justify-between"
                  style={{ color: "var(--fg)" }}
                >
                  <span>Export {fmt.toUpperCase()}</span>
                  <span className="font-mono-num text-[10px]" style={{ color: "var(--muted)" }}>
                    .{fmt}
                  </span>
                </button>
              ))}
            </div>
          )}
        </div>

        {/* Undo / Redo (unsaved drafts + persistent saved SQLite batches) */}
        <div
          className="inline-flex items-center rounded border overflow-hidden"
          style={{ borderColor: "var(--border)", backgroundColor: "var(--elevated)" }}
        >
          <button
            type="button"
            onClick={() => void undo()}
            disabled={!canUndo}
            aria-label="Undo edit"
            title={
              undoStack.length > 0
                ? "Undo draft edit (Ctrl+Z)"
                : savedUndoCount > 0
                  ? `Undo last saved disk batch (${savedUndoCount} available, Ctrl+Z)`
                  : "Undo (Ctrl+Z)"
            }
            className="p-1.5 grs-transition hover:bg-[var(--hover)]"
            style={{ color: "var(--fg)" }}
          >
            <Undo2 className="w-3.5 h-3.5" strokeWidth={1.75} aria-hidden="true" />
          </button>
          <button
            type="button"
            onClick={() => void redo()}
            disabled={!canRedo}
            aria-label="Redo edit"
            title={
              redoStack.length > 0
                ? "Redo draft edit (Ctrl+Y)"
                : savedRedoCount > 0
                  ? `Redo last undone disk batch (${savedRedoCount} available, Ctrl+Y)`
                  : "Redo (Ctrl+Y)"
            }
            className="p-1.5 border-l grs-transition hover:bg-[var(--hover)]"
            style={{ color: "var(--fg)", borderColor: "var(--border)" }}
          >
            <Redo2 className="w-3.5 h-3.5" strokeWidth={1.75} aria-hidden="true" />
          </button>
        </div>

        {/* Keep File Modified Date toggle right beside Save */}
        <button
          type="button"
          onClick={() => setWritePolicy({ preserve_mtime: !writePolicy.preserve_mtime })}
          aria-pressed={writePolicy.preserve_mtime}
          title="Keep original file modified date (mtime) when writing metadata"
          className="hidden xl:inline-flex items-center gap-1 px-2 py-1 rounded text-[11px] font-medium border grs-transition"
          style={{
            backgroundColor: writePolicy.preserve_mtime ? "var(--tagged-bg)" : "var(--elevated)",
            borderColor: writePolicy.preserve_mtime ? "var(--tagged)" : "var(--border)",
            color: writePolicy.preserve_mtime ? "var(--tagged)" : "var(--muted)",
          }}
        >
          <Clock className="w-3 h-3" strokeWidth={1.75} aria-hidden="true" />
          <span>Keep Date</span>
        </button>

        {/* Primary CTA: Save Dirty */}
        <button
          type="button"
          onClick={() => void saveDirty()}
          disabled={dirtyCount === 0 || isSaving}
          className="inline-flex items-center gap-1.5 px-2.5 py-1 rounded text-xs font-semibold grs-transition"
          style={{
            backgroundColor: dirtyCount > 0 ? "var(--primary)" : "var(--elevated)",
            color: dirtyCount > 0 ? "var(--on-primary)" : "var(--muted)",
            border: dirtyCount > 0 ? "1px solid var(--primary)" : "1px solid var(--border)",
          }}
          title="Write queued metadata edits to disk (Ctrl+S)"
        >
          {isSaving ? (
            <Loader2 className="w-3.5 h-3.5 animate-spin" strokeWidth={2} aria-hidden="true" />
          ) : (
            <Save className="w-3.5 h-3.5" strokeWidth={2} aria-hidden="true" />
          )}
          <span>Save</span>
          {dirtyCount > 0 && (
            <span
              className="px-1.5 py-0.2 rounded-full text-[10px] font-mono-num font-bold"
              style={{
                backgroundColor: "var(--dirty)",
                color: "#111113",
              }}
            >
              {dirtyCount}
            </span>
          )}
        </button>

        {/* Utility Icons: Theme, Telemetry, Inspector */}
        <div
          className="flex items-center gap-0.5 pl-1 border-l"
          style={{ borderColor: "var(--border)" }}
        >
          <button
            type="button"
            onClick={() => setShowThemeModal(true)}
            aria-label="Open theme engine"
            title="Theme Engine (Darkroom / Daylight / Obsidian / Custom JSON)"
            className="p-1.5 rounded grs-transition hover:bg-[var(--hover)]"
            style={{ color: "var(--fg)" }}
          >
            <Palette className="w-4 h-4" strokeWidth={1.75} aria-hidden="true" />
          </button>

          <button
            type="button"
            onClick={() => setShowTelemetryDrawer(!showTelemetryDrawer)}
            aria-label="Toggle performance telemetry drawer"
            aria-pressed={showTelemetryDrawer}
            title="Performance Diagnostics Drawer"
            className="p-1.5 rounded grs-transition hover:bg-[var(--hover)]"
            style={{
              color: showTelemetryDrawer ? "var(--primary-text)" : "var(--fg)",
              backgroundColor: showTelemetryDrawer ? "var(--primary-bg)" : "transparent",
            }}
          >
            <Activity className="w-4 h-4" strokeWidth={1.75} aria-hidden="true" />
          </button>

          <button
            type="button"
            onClick={() => setShowInspector(!showInspector)}
            aria-label={showInspector ? "Hide metadata inspector" : "Show metadata inspector"}
            aria-pressed={showInspector}
            title="Toggle Metadata Inspector"
            className="p-1.5 rounded grs-transition hover:bg-[var(--hover)]"
            style={{ color: showInspector ? "var(--fg)" : "var(--muted)" }}
          >
            <PanelRight className="w-4 h-4" strokeWidth={1.75} aria-hidden="true" />
          </button>
        </div>
      </div>
    </header>
  );
};
