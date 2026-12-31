import React, { useEffect, useRef, useState } from "react";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { Upload } from "lucide-react";
import { BenchmarkDrawer } from "./components/BenchmarkDrawer";
import { GpxSyncDialog } from "./components/GpxSyncDialog";
import { MapPane } from "./components/MapPane";
import { MetadataInspector } from "./components/MetadataInspector";
import { PhotoGrid } from "./components/PhotoGrid";
import { PreviewModal } from "./components/PreviewModal";
import { Sidebar } from "./components/Sidebar";
import { TelemetryBar } from "./components/TelemetryBar";
import { ThemeModal } from "./components/ThemeModal";
import { ToastContainer } from "./components/ToastContainer";
import { TopToolbar } from "./components/TopToolbar";
import { isTauriRuntime } from "./lib/tauriApi";
import { useAppStore } from "./store/useAppStore";

export const App: React.FC = () => {
  const bootstrap = useAppStore((s) => s.bootstrap);
  const showSidebar = useAppStore((s) => s.showSidebar);
  const showInspector = useAppStore((s) => s.showInspector);
  const saveDirty = useAppStore((s) => s.saveDirty);
  const undo = useAppStore((s) => s.undo);
  const redo = useAppStore((s) => s.redo);
  const copyActiveMetadata = useAppStore((s) => s.copyActiveMetadata);
  const pasteMetadataToSelected = useAppStore((s) => s.pasteMetadataToSelected);
  const openDroppedPaths = useAppStore((s) => s.openDroppedPaths);
  const pushToast = useAppStore((s) => s.pushToast);

  // Split ratio between PhotoGrid (left) and MapPane (right), percentage for PhotoGrid
  const [gridSplitPct, setGridSplitPct] = useState(54);
  const [isDragOver, setIsDragOver] = useState(false);
  const centerRef = useRef<HTMLDivElement>(null);
  const draggingRef = useRef(false);

  useEffect(() => {
    void bootstrap();
  }, [bootstrap]);

  // Native Tauri v2 drag-and-drop (files or folders onto window) + HTML5 fallback
  useEffect(() => {
    if (!isTauriRuntime()) return;
    let unlisten: (() => void) | null = null;
    void getCurrentWebview()
      .onDragDropEvent((event) => {
        if (event.payload.type === "enter" || event.payload.type === "over") {
          setIsDragOver(true);
        } else if (event.payload.type === "leave") {
          setIsDragOver(false);
        } else if (event.payload.type === "drop") {
          setIsDragOver(false);
          if (event.payload.paths.length > 0) {
            void openDroppedPaths(event.payload.paths);
          }
        }
      })
      .then((fn) => {
        unlisten = fn;
      })
      .catch(() => {
        // ignore outside Tauri webview
      });
    return () => {
      unlisten?.();
    };
  }, [openDroppedPaths]);

  // Global keyboard shortcuts
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      const target = e.target as HTMLElement | null;
      const isTextInput =
        target != null &&
        (target.tagName === "INPUT" ||
          target.tagName === "TEXTAREA" ||
          target.tagName === "SELECT" ||
          target.isContentEditable);

      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "s") {
        e.preventDefault();
        void saveDirty();
        return;
      }

      if (isTextInput) return;

      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "z") {
        e.preventDefault();
        if (e.shiftKey) void redo();
        else void undo();
      } else if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "y") {
        e.preventDefault();
        void redo();
      } else if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "c") {
        const selectionText = window.getSelection()?.toString() ?? "";
        if (selectionText.length === 0) {
          e.preventDefault();
          copyActiveMetadata();
        }
      } else if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "v") {
        e.preventDefault();
        pasteMetadataToSelected();
      }
    };

    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [saveDirty, undo, redo, copyActiveMetadata, pasteMetadataToSelected]);

  // Resizable splitter drag handling
  useEffect(() => {
    const onMove = (e: PointerEvent) => {
      if (!draggingRef.current || !centerRef.current) return;
      const rect = centerRef.current.getBoundingClientRect();
      if (rect.width <= 0) return;
      const pct = ((e.clientX - rect.left) / rect.width) * 100;
      setGridSplitPct(Math.max(28, Math.min(76, pct)));
    };
    const onUp = () => {
      draggingRef.current = false;
      document.body.style.cursor = "";
    };
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
    return () => {
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
    };
  }, []);

  return (
    <div
      className="relative h-screen w-screen flex flex-col overflow-hidden"
      style={{ backgroundColor: "var(--bg)", color: "var(--fg)" }}
      onDragOver={(e) => {
        if (!isTauriRuntime()) {
          e.preventDefault();
          setIsDragOver(true);
        }
      }}
      onDragLeave={() => {
        if (!isTauriRuntime()) setIsDragOver(false);
      }}
      onDrop={(e) => {
        if (!isTauriRuntime()) {
          e.preventDefault();
          setIsDragOver(false);
          const names = Array.from(e.dataTransfer.files).map((f) => f.name);
          if (names.length > 0) {
            pushToast(
              "info",
              `Browser preview received ${names.length} file(s)`,
              "Use the native Tauri desktop app for direct local JPEG / PNG / MP4 disk writes.",
            );
          }
        }
      }}
    >
      {isDragOver && (
        <div
          role="status"
          className="fixed inset-0 z-50 flex items-center justify-center pointer-events-none"
          style={{ backgroundColor: "rgba(14, 165, 233, 0.14)", backdropFilter: "blur(3px)" }}
        >
          <div
            className="px-6 py-4 rounded-xl border-2 border-dashed flex items-center gap-3 text-sm font-semibold"
            style={{
              backgroundColor: "var(--surface)",
              borderColor: "var(--primary)",
              color: "var(--fg)",
              boxShadow: "var(--shadow-lg)",
            }}
          >
            <Upload className="w-5 h-5" style={{ color: "var(--primary-text)" }} aria-hidden="true" />
            <span>Drop JPEG, PNG, MP4, RAW files or a folder to open</span>
          </div>
        </div>
      )}
      <TopToolbar />

      <div className="flex-1 min-h-0 flex overflow-hidden">
        {showSidebar && <Sidebar />}

        {/* Main Center Stage: Virtualized Photo Grid/Table + Resizable Splitter + MapLibre WebGL2 */}
        <main ref={centerRef} className="flex-1 min-w-0 flex overflow-hidden">
          <div
            className="min-w-[240px] h-full flex flex-col min-h-0"
            style={{ width: `${gridSplitPct}%` }}
          >
            <PhotoGrid />
          </div>

          <div
            role="separator"
            aria-orientation="vertical"
            aria-label="Resize photo grid and map panes"
            aria-valuenow={Math.round(gridSplitPct)}
            aria-valuemin={28}
            aria-valuemax={76}
            tabIndex={0}
            onPointerDown={() => {
              draggingRef.current = true;
              document.body.style.cursor = "col-resize";
            }}
            onKeyDown={(e) => {
              if (e.key === "ArrowLeft") setGridSplitPct((v) => Math.max(28, v - 4));
              if (e.key === "ArrowRight") setGridSplitPct((v) => Math.min(76, v + 4));
            }}
            className="w-1.5 shrink-0 cursor-col-resize grs-transition hover:bg-[var(--primary)]"
            style={{ backgroundColor: "var(--border-subtle)" }}
            title="Drag to resize photo list and map"
          />

          <div className="flex-1 min-w-[260px] h-full flex flex-col min-h-0">
            <MapPane />
          </div>
        </main>

        {showInspector && <MetadataInspector />}
      </div>

      <BenchmarkDrawer />
      <TelemetryBar />

      {/* Modals & Notifications */}
      <PreviewModal />
      <GpxSyncDialog />
      <ThemeModal />
      <ToastContainer />
    </div>
  );
};

export default App;
