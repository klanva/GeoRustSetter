import { create } from "zustand";
import { DEMO_FOLDER_PATH } from "../lib/demoData";
import {
  applyPatchToRecord,
  extractCopyablePatch,
  haversineMeters,
  isPatchNonEmpty,
  mergePatch,
} from "../lib/format";
import {
  clearThumbCache as apiClearThumbCache,
  deleteFavorite as apiDeleteFavorite,
  deleteTemplate as apiDeleteTemplate,
  exportPhotos as apiExportPhotos,
  getTelemetry as apiGetTelemetry,
  isTauriRuntime,
  listFavorites as apiListFavorites,
  listTemplates as apiListTemplates,
  listUndoHistory as apiListUndoHistory,
  loadTracks as apiLoadTracks,
  lookupElevationBatch as apiLookupElevationBatch,
  openFiles as apiOpenFiles,
  openFolderDialog,
  openMediaFilesDialog,
  openTrackFilesDialog,
  prewarmThumbs as apiPrewarmThumbs,
  redoLatestSaved as apiRedoLatestSaved,
  reverseGeocodeBatch as apiReverseGeocodeBatch,
  saveExportDialog,
  saveFavorite as apiSaveFavorite,
  saveMetadataBatch as apiSaveMetadataBatch,
  saveTemplate as apiSaveTemplate,
  scanFolder as apiScanFolder,
  syncBuddyFolder as apiSyncBuddyFolder,
  undoLatestSaved as apiUndoLatestSaved,
} from "../lib/tauriApi";
import {
  applyThemeToDocument,
  loadPersistedTheme,
  persistTheme,
  type ThemeId,
  type ThemeSeeds,
} from "../lib/themes";
import {
  isRawFormat,
  isVideoFormat,
  type BuddySyncOptions,
  type ExportFormat,
  type FavoriteLocation,
  type GpsFilter,
  type MetadataPatch,
  type MetadataTemplate,
  type PhotoFormat,
  type PhotoRecord,
  type ScanProgress,
  type SortField,
  type TelemetryMetrics,
  type ToastMessage,
  type Track,
  type WritePolicy,
} from "../types/models";

export type MapStyleId = "esri-sat" | "osm" | "osm-dark" | "opentopo";
export type ViewMode = "grid" | "table";
export type ThumbSize = "sm" | "md" | "lg";
export type MapDisplayMode = "pins" | "clustered";
export type MediaTypeQuickFilter = "all" | "jpeg" | "png" | "mp4" | "raw";

type DirtyMap = Record<string, MetadataPatch>;

const DEFAULT_WRITE_POLICY: WritePolicy = {
  jpeg_mode: "surgical_segment_splice",
  raw_mode: "xmp_sidecar",
  dng_use_sidecar: true,
  preserve_mtime: true,
  create_backup: false,
  write_dual_iptc_xmp: true,
  iptc_utf8: true,
  auto_add_location_to_keywords: false,
  copy_taken_to_all_dates: true,
};

const DEFAULT_TELEMETRY: TelemetryMetrics = {
  scan_ms: 0,
  scan_files_per_sec: 0,
  thumb_cache_hits_ram: 0,
  thumb_cache_hits_disk: 0,
  thumb_cache_misses: 0,
  thumb_cache_hit_rate_pct: 100,
  thumb_cache_entries: 0,
  thumb_cache_bytes: 0,
  last_save_files: 0,
  last_save_ms: 0,
  last_save_files_per_sec: 0,
  last_save_bytes: 0,
  geocoder_places_loaded: 0,
  geocoder_avg_us: 0,
  catalog_indexed_photos: 0,
  threads: typeof navigator !== "undefined" ? navigator.hardwareConcurrency || 12 : 12,
  runtime: isTauriRuntime() ? "tauri" : "browser",
};

const persistedTheme = loadPersistedTheme();
applyThemeToDocument(persistedTheme.themeId, persistedTheme.customSeeds);

export interface AppState {
  // Folder & catalog
  folderPath: string;
  recursive: boolean;
  isScanning: boolean;
  isSaving: boolean;
  scanProgress: ScanProgress | null;
  photos: PhotoRecord[];
  dirtyPatches: DirtyMap;
  undoStack: DirtyMap[];
  redoStack: DirtyMap[];
  savedUndoCount: number;
  savedRedoCount: number;
  clipboardPatch: MetadataPatch | null;

  // Selection & hover
  selectedPaths: string[];
  activePath: string | null;
  hoveredPath: string | null;
  lastClickedIndex: number | null;

  // Facets & sorting
  gpsFilter: GpsFilter;
  mediaQuickFilter: MediaTypeQuickFilter;
  rawOnly: boolean;
  formatFilter: PhotoFormat | "all";
  minRating: number;
  searchText: string;
  nearbyRadiusKm: number | null;
  sortBy: SortField;
  sortDesc: boolean;

  // View & workbench layout
  viewMode: ViewMode;
  thumbSize: ThumbSize;
  mapStyleId: MapStyleId;
  mapDisplayMode: MapDisplayMode;
  mapAssignMode: boolean;
  mapCenterRequest: { lat: number; lon: number; zoom?: number; seq: number } | null;
  mapFitAllSeq: number;
  showSidebar: boolean;
  showInspector: boolean;
  showTelemetryDrawer: boolean;
  showThemeModal: boolean;
  showGpxDialog: boolean;
  previewPath: string | null;

  // Policy, tracks, favorites, templates
  writePolicy: WritePolicy;
  favorites: FavoriteLocation[];
  templates: MetadataTemplate[];
  tracks: Track[];
  hiddenTrackIds: Record<string, boolean>;

  // Telemetry & toasts
  telemetry: TelemetryMetrics;
  toasts: ToastMessage[];

  // Theme
  themeId: ThemeId;
  customSeeds: ThemeSeeds;

  // Actions
  bootstrap: () => Promise<void>;
  setFolderPath: (path: string) => void;
  toggleRecursive: () => void;
  pickAndScanFolder: () => Promise<void>;
  pickAndOpenFiles: () => Promise<void>;
  openDroppedPaths: (paths: string[]) => Promise<void>;
  scanCurrentFolder: (overridePath?: string, overrideRecursive?: boolean) => Promise<void>;

  // Selection & hover
  selectSingle: (path: string, index?: number) => void;
  toggleSelect: (path: string, index?: number) => void;
  selectRange: (orderedPaths: string[], toIndex: number) => void;
  selectAll: (orderedPaths: string[]) => void;
  clearSelection: () => void;
  setHoveredPath: (path: string | null) => void;

  // Filters & view
  setGpsFilter: (filter: GpsFilter) => void;
  setMediaQuickFilter: (filter: MediaTypeQuickFilter) => void;
  setRawOnly: (rawOnly: boolean) => void;
  setFormatFilter: (fmt: PhotoFormat | "all") => void;
  setMinRating: (rating: number) => void;
  setSearchText: (q: string) => void;
  setNearbyRadiusKm: (km: number | null) => void;
  clearAllFilters: () => void;
  setSort: (field: SortField) => void;
  setViewMode: (mode: ViewMode) => void;
  setThumbSize: (size: ThumbSize) => void;
  setMapStyleId: (style: MapStyleId) => void;
  setMapDisplayMode: (mode: MapDisplayMode) => void;
  setMapAssignMode: (on: boolean) => void;
  requestMapFocus: (lat: number, lon: number, zoom?: number) => void;
  requestMapFitAll: () => void;
  setShowSidebar: (v: boolean) => void;
  setShowInspector: (v: boolean) => void;
  setShowTelemetryDrawer: (v: boolean) => void;
  setShowThemeModal: (v: boolean) => void;
  setShowGpxDialog: (v: boolean) => void;
  setPreviewPath: (path: string | null) => void;

  // Editing & undo/redo
  patchPaths: (paths: string[], patch: MetadataPatch) => void;
  patchMultipleDistinct: (entries: Array<{ path: string; patch: MetadataPatch }>) => void;
  revertPaths: (paths: string[]) => void;
  copyActiveMetadata: () => void;
  pasteMetadataToSelected: () => void;
  undo: () => Promise<void>;
  redo: () => Promise<void>;
  saveDirty: () => Promise<void>;
  setWritePolicy: (partial: Partial<WritePolicy>) => void;

  // Geo & Track & Buddy actions
  reverseGeocodeTarget: (paths?: string[]) => Promise<void>;
  lookupElevationTarget: (paths?: string[]) => Promise<void>;
  pickAndLoadTracks: () => Promise<void>;
  toggleTrackVisibility: (id: string) => void;
  removeTrack: (id: string) => void;
  runBuddySync: () => Promise<void>;
  runExport: (format: ExportFormat) => Promise<void>;

  // Favorites & Templates
  addFavoriteFromActive: (name: string) => Promise<void>;
  applyFavoriteToSelected: (fav: FavoriteLocation) => void;
  removeFavorite: (id: string) => Promise<void>;
  addTemplateFromActive: (name: string) => Promise<void>;
  applyTemplateToSelected: (tpl: MetadataTemplate) => void;
  removeTemplate: (id: string) => Promise<void>;

  // Telemetry & cache
  refreshTelemetry: () => Promise<void>;
  clearCache: () => Promise<void>;
  prewarmCurrentFolder: () => Promise<void>;

  // Theme
  setThemeId: (id: ThemeId) => void;
  setCustomSeeds: (seeds: ThemeSeeds) => void;

  // Toasts
  pushToast: (kind: ToastMessage["kind"], title: string, detail?: string) => void;
  dismissToast: (id: string) => void;
}

export function getEffectivePhotos(
  photos: PhotoRecord[],
  dirtyPatches: DirtyMap,
): PhotoRecord[] {
  if (Object.keys(dirtyPatches).length === 0) return photos;
  return photos.map((p) => {
    const patch = dirtyPatches[p.path];
    return patch ? applyPatchToRecord(p, patch) : p;
  });
}

export function getFilteredSortedPhotos(state: {
  photos: PhotoRecord[];
  dirtyPatches: DirtyMap;
  activePath: string | null;
  gpsFilter: GpsFilter;
  mediaQuickFilter?: MediaTypeQuickFilter;
  rawOnly: boolean;
  formatFilter: PhotoFormat | "all";
  minRating: number;
  searchText: string;
  nearbyRadiusKm: number | null;
  sortBy: SortField;
  sortDesc: boolean;
}): PhotoRecord[] {
  const effective = getEffectivePhotos(state.photos, state.dirtyPatches);
  const activePhoto =
    state.nearbyRadiusKm != null && state.activePath
      ? effective.find((p) => p.path === state.activePath) ?? null
      : null;
  const searchLower = state.searchText.trim().toLowerCase();
  const quick = state.mediaQuickFilter ?? (state.rawOnly ? "raw" : "all");

  const filtered = effective.filter((photo) => {
    if (state.gpsFilter === "tagged" && !photo.geo) return false;
    if (state.gpsFilter === "untagged" && photo.geo) return false;
    if (quick === "jpeg" && photo.format !== "jpeg") return false;
    if (quick === "png" && photo.format !== "png") return false;
    if (quick === "mp4" && !isVideoFormat(photo.format)) return false;
    if ((quick === "raw" || state.rawOnly) && !isRawFormat(photo.format)) return false;
    if (state.formatFilter !== "all" && photo.format !== state.formatFilter) return false;
    if (state.minRating > 0 && (photo.editorial.rating ?? 0) < state.minRating) return false;

    if (searchLower.length > 0) {
      const hay = [
        photo.file_name,
        photo.location.sublocation,
        photo.location.city,
        photo.location.state,
        photo.location.country,
        photo.location.country_code,
        photo.camera.make,
        photo.camera.model,
        photo.camera.lens,
        photo.editorial.title,
        photo.editorial.caption,
        ...photo.editorial.keywords,
        ...photo.editorial.foreign_keys,
      ]
        .filter(Boolean)
        .join(" ")
        .toLowerCase();
      if (!hay.includes(searchLower)) return false;
    }

    if (state.nearbyRadiusKm != null && activePhoto?.geo) {
      if (!photo.geo) return false;
      const distKm =
        haversineMeters(
          activePhoto.geo.lat,
          activePhoto.geo.lon,
          photo.geo.lat,
          photo.geo.lon,
        ) / 1000;
      if (distKm > state.nearbyRadiusKm) return false;
    }

    return true;
  });

  const dir = state.sortDesc ? -1 : 1;
  filtered.sort((a, b) => {
    let cmp = 0;
    switch (state.sortBy) {
      case "file_name":
        cmp = a.file_name.localeCompare(b.file_name, undefined, { numeric: true });
        break;
      case "taken_at":
        cmp = (a.taken_at_unix_ms ?? 0) - (b.taken_at_unix_ms ?? 0);
        break;
      case "file_size":
        cmp = a.file_size - b.file_size;
        break;
      case "city":
        cmp = (a.location.city ?? "").localeCompare(b.location.city ?? "");
        break;
      case "rating":
        cmp = (a.editorial.rating ?? 0) - (b.editorial.rating ?? 0);
        break;
    }
    return cmp * dir;
  });

  return filtered;
}

function cloneDirtyMap(map: DirtyMap): DirtyMap {
  return structuredClone(map);
}

export const useAppStore = create<AppState>((set, get) => ({
  folderPath: isTauriRuntime() ? "" : DEMO_FOLDER_PATH,
  recursive: false,
  isScanning: false,
  isSaving: false,
  scanProgress: null,
  photos: [],
  dirtyPatches: {},
  undoStack: [],
  redoStack: [],
  savedUndoCount: 0,
  savedRedoCount: 0,
  clipboardPatch: null,

  selectedPaths: [],
  activePath: null,
  hoveredPath: null,
  lastClickedIndex: null,

  gpsFilter: "all",
  mediaQuickFilter: "all",
  rawOnly: false,
  formatFilter: "all",
  minRating: 0,
  searchText: "",
  nearbyRadiusKm: null,
  sortBy: "taken_at",
  sortDesc: false,

  viewMode: "grid",
  thumbSize: "md",
  mapStyleId: "esri-sat",
  mapDisplayMode: "pins",
  mapAssignMode: false,
  mapCenterRequest: null,
  mapFitAllSeq: 0,
  showSidebar: true,
  showInspector: true,
  showTelemetryDrawer: false,
  showThemeModal: false,
  showGpxDialog: false,
  previewPath: null,

  writePolicy: { ...DEFAULT_WRITE_POLICY },
  favorites: [],
  templates: [],
  tracks: [],
  hiddenTrackIds: {},

  telemetry: { ...DEFAULT_TELEMETRY },
  toasts: [],

  themeId: persistedTheme.themeId,
  customSeeds: persistedTheme.customSeeds,

  bootstrap: async () => {
    try {
      const [favorites, templates, telemetry, history] = await Promise.all([
        apiListFavorites(),
        apiListTemplates(),
        apiGetTelemetry(),
        apiListUndoHistory(),
      ]);
      const savedUndoCount = history.filter((h) => !h.undone).length;
      const savedRedoCount = history.filter((h) => h.undone).length;
      set({ favorites, templates, telemetry, savedUndoCount, savedRedoCount });

      if (!isTauriRuntime()) {
        const tracks = await apiLoadTracks([]);
        set({ tracks });
        await get().scanCurrentFolder(DEMO_FOLDER_PATH, false);
      }
    } catch (err) {
      get().pushToast(
        "error",
        "Initialization error",
        err instanceof Error ? err.message : String(err),
      );
    }
  },

  setFolderPath: (folderPath) => set({ folderPath }),

  toggleRecursive: () => {
    const next = !get().recursive;
    set({ recursive: next });
    if (get().folderPath.trim()) {
      void get().scanCurrentFolder(get().folderPath, next);
    }
  },

  pickAndScanFolder: async () => {
    const picked = await openFolderDialog(get().folderPath || undefined);
    if (!picked) return;
    set({ folderPath: picked });
    await get().scanCurrentFolder(picked, get().recursive);
  },

  pickAndOpenFiles: async () => {
    const files = await openMediaFilesDialog(get().folderPath || undefined);
    if (files.length === 0) return;
    await get().openDroppedPaths(files);
  },

  openDroppedPaths: async (paths) => {
    if (paths.length === 0) return;
    set({
      isScanning: true,
      scanProgress: { scanned: 0, total: paths.length, current_file: "Opening media..." },
    });
    try {
      const res = await apiOpenFiles(paths, (progress) => {
        set({ scanProgress: progress });
      });
      const firstPath = res.photos[0]?.path ?? null;
      const taggedCount = res.photos.filter((p) => p.geo != null).length;
      const autoMapMode: MapDisplayMode = taggedCount > 5000 ? "clustered" : "pins";
      set({
        folderPath: res.root,
        photos: res.photos,
        dirtyPatches: {},
        undoStack: [],
        redoStack: [],
        selectedPaths: firstPath ? [firstPath] : [],
        activePath: firstPath,
        hoveredPath: null,
        lastClickedIndex: firstPath ? 0 : null,
        isScanning: false,
        scanProgress: null,
        mapDisplayMode: autoMapMode,
        mapFitAllSeq: get().mapFitAllSeq + 1,
      });
      const telemetry = await apiGetTelemetry();
      set({
        telemetry: {
          ...telemetry,
          scan_ms: res.elapsed_ms,
          scan_files_per_sec:
            res.elapsed_ms > 0 ? Math.round((res.photos.length / res.elapsed_ms) * 1000) : 0,
        },
      });
      get().pushToast(
        "success",
        `Opened ${res.photos.length.toLocaleString()} media file(s)`,
        `${res.elapsed_ms} ms`,
      );
    } catch (err) {
      set({ isScanning: false, scanProgress: null });
      get().pushToast(
        "error",
        "Failed to open media files",
        err instanceof Error ? err.message : String(err),
      );
    }
  },

  scanCurrentFolder: async (overridePath, overrideRecursive) => {
    const root = (overridePath ?? get().folderPath).trim();
    const recursive = overrideRecursive ?? get().recursive;
    if (!root) {
      get().pushToast("warning", "No folder path specified", "Enter a folder path or click Open.");
      return;
    }

    set({ isScanning: true, scanProgress: { scanned: 0, total: 0, current_file: "Scanning..." } });
    try {
      const res = await apiScanFolder(root, recursive, (progress) => {
        set({ scanProgress: progress });
      });
      const firstPath = res.photos[0]?.path ?? null;
      const taggedCount = res.photos.filter((p) => p.geo != null).length;
      const autoMapMode: MapDisplayMode = taggedCount > 5000 ? "clustered" : "pins";

      set({
        folderPath: res.root,
        recursive: res.recursive,
        photos: res.photos,
        dirtyPatches: {},
        undoStack: [],
        redoStack: [],
        selectedPaths: firstPath ? [firstPath] : [],
        activePath: firstPath,
        hoveredPath: null,
        lastClickedIndex: firstPath ? 0 : null,
        isScanning: false,
        scanProgress: null,
        mapDisplayMode: autoMapMode,
        mapFitAllSeq: get().mapFitAllSeq + 1,
      });

      const telemetry = await apiGetTelemetry();
      set({
        telemetry: {
          ...telemetry,
          scan_ms: res.elapsed_ms,
          scan_files_per_sec:
            res.elapsed_ms > 0 ? Math.round((res.photos.length / res.elapsed_ms) * 1000) : 0,
        },
      });
      get().pushToast(
        "success",
        `Loaded ${res.photos.length.toLocaleString()} photo(s)`,
        `${res.elapsed_ms} ms (${res.unchanged_count} cached, ${res.parsed_count} parsed)`,
      );
    } catch (err) {
      set({ isScanning: false, scanProgress: null });
      get().pushToast(
        "error",
        "Folder scan failed",
        err instanceof Error ? err.message : String(err),
      );
    }
  },

  selectSingle: (path, index) => {
    set({
      selectedPaths: [path],
      activePath: path,
      lastClickedIndex: index ?? null,
    });
  },

  toggleSelect: (path, index) => {
    const current = get().selectedPaths;
    const exists = current.includes(path);
    const next = exists ? current.filter((p) => p !== path) : [...current, path];
    set({
      selectedPaths: next,
      activePath: exists ? (next[next.length - 1] ?? null) : path,
      lastClickedIndex: index ?? get().lastClickedIndex,
    });
  },

  selectRange: (orderedPaths, toIndex) => {
    const fromIndex = get().lastClickedIndex ?? 0;
    const start = Math.max(0, Math.min(fromIndex, toIndex));
    const end = Math.min(orderedPaths.length - 1, Math.max(fromIndex, toIndex));
    const slice = orderedPaths.slice(start, end + 1);
    const active = orderedPaths[toIndex] ?? slice[slice.length - 1] ?? null;
    set({
      selectedPaths: slice,
      activePath: active,
    });
  },

  selectAll: (orderedPaths) => {
    set({
      selectedPaths: orderedPaths,
      activePath: get().activePath ?? orderedPaths[0] ?? null,
    });
  },

  clearSelection: () => set({ selectedPaths: [], activePath: null, lastClickedIndex: null }),

  setHoveredPath: (hoveredPath) => set({ hoveredPath }),

  setGpsFilter: (gpsFilter) => set({ gpsFilter }),
  setMediaQuickFilter: (mediaQuickFilter) =>
    set({ mediaQuickFilter, rawOnly: mediaQuickFilter === "raw" }),
  setRawOnly: (rawOnly) =>
    set({ rawOnly, mediaQuickFilter: rawOnly ? "raw" : "all" }),
  setFormatFilter: (formatFilter) => set({ formatFilter }),
  setMinRating: (minRating) => set({ minRating }),
  setSearchText: (searchText) => set({ searchText }),
  setNearbyRadiusKm: (nearbyRadiusKm) => set({ nearbyRadiusKm }),
  clearAllFilters: () =>
    set({
      gpsFilter: "all",
      mediaQuickFilter: "all",
      rawOnly: false,
      formatFilter: "all",
      minRating: 0,
      searchText: "",
      nearbyRadiusKm: null,
    }),

  setSort: (field) => {
    if (get().sortBy === field) {
      set({ sortDesc: !get().sortDesc });
    } else {
      set({ sortBy: field, sortDesc: false });
    }
  },

  setViewMode: (viewMode) => set({ viewMode }),
  setThumbSize: (thumbSize) => set({ thumbSize }),
  setMapStyleId: (mapStyleId) => set({ mapStyleId }),
  setMapDisplayMode: (mapDisplayMode) => set({ mapDisplayMode }),
  setMapAssignMode: (mapAssignMode) => set({ mapAssignMode }),
  requestMapFocus: (lat, lon, zoom) =>
    set({
      mapCenterRequest: {
        lat,
        lon,
        zoom,
        seq: (get().mapCenterRequest?.seq ?? 0) + 1,
      },
    }),
  requestMapFitAll: () => set({ mapFitAllSeq: get().mapFitAllSeq + 1 }),
  setShowSidebar: (showSidebar) => set({ showSidebar }),
  setShowInspector: (showInspector) => set({ showInspector }),
  setShowTelemetryDrawer: (showTelemetryDrawer) => set({ showTelemetryDrawer }),
  setShowThemeModal: (showThemeModal) => set({ showThemeModal }),
  setShowGpxDialog: (showGpxDialog) => set({ showGpxDialog }),
  setPreviewPath: (previewPath) => set({ previewPath }),

  patchPaths: (paths, patch) => {
    if (paths.length === 0 || !isPatchNonEmpty(patch)) return;
    const prev = cloneDirtyMap(get().dirtyPatches);
    const next: DirtyMap = { ...prev };
    for (const p of paths) {
      next[p] = mergePatch(next[p], patch);
    }
    set({
      dirtyPatches: next,
      undoStack: [...get().undoStack.slice(-49), prev],
      redoStack: [],
    });
  },

  patchMultipleDistinct: (entries) => {
    if (entries.length === 0) return;
    const prev = cloneDirtyMap(get().dirtyPatches);
    const next: DirtyMap = { ...prev };
    for (const { path, patch } of entries) {
      if (isPatchNonEmpty(patch)) {
        next[path] = mergePatch(next[path], patch);
      }
    }
    set({
      dirtyPatches: next,
      undoStack: [...get().undoStack.slice(-49), prev],
      redoStack: [],
    });
  },

  revertPaths: (paths) => {
    const prev = cloneDirtyMap(get().dirtyPatches);
    let changed = false;
    const next: DirtyMap = { ...prev };
    for (const p of paths) {
      if (p in next) {
        delete next[p];
        changed = true;
      }
    }
    if (!changed) return;
    set({
      dirtyPatches: next,
      undoStack: [...get().undoStack.slice(-49), prev],
      redoStack: [],
    });
    get().pushToast("info", `Reverted unsaved edits for ${paths.length} photo(s)`);
  },

  copyActiveMetadata: () => {
    const { activePath, photos, dirtyPatches } = get();
    if (!activePath) return;
    const base = photos.find((p) => p.path === activePath);
    if (!base) return;
    const effective = applyPatchToRecord(base, dirtyPatches[activePath]);
    set({ clipboardPatch: extractCopyablePatch(effective) });
    get().pushToast("info", "Copied geo & location metadata", effective.file_name);
  },

  pasteMetadataToSelected: () => {
    const { clipboardPatch, selectedPaths } = get();
    if (!clipboardPatch || selectedPaths.length === 0) {
      get().pushToast("warning", "Nothing to paste", "Copy metadata from a photo with Ctrl+C first.");
      return;
    }
    get().patchPaths(selectedPaths, clipboardPatch);
    get().pushToast(
      "success",
      `Pasted metadata to ${selectedPaths.length} photo(s)`,
      "Queued in unsaved changes — press Ctrl+S to write.",
    );
  },

  undo: async () => {
    const stack = get().undoStack;
    if (stack.length > 0) {
      const previous = stack[stack.length - 1];
      const current = cloneDirtyMap(get().dirtyPatches);
      set({
        dirtyPatches: previous,
        undoStack: stack.slice(0, -1),
        redoStack: [...get().redoStack.slice(-49), current],
      });
      return;
    }

    if (get().savedUndoCount > 0) {
      try {
        const report = await apiUndoLatestSaved(get().writePolicy);
        if (!report) return;
        const history = await apiListUndoHistory();
        set({
          savedUndoCount: history.filter((h) => !h.undone).length,
          savedRedoCount: history.filter((h) => h.undone).length,
        });
        const folder = get().folderPath.trim();
        if (folder && isTauriRuntime()) {
          await get().scanCurrentFolder(folder, get().recursive);
        }
        get().pushToast(
          "info",
          `Undid saved batch (${report.succeeded} file(s))`,
          `${report.wall_ms} ms`,
        );
      } catch (err) {
        get().pushToast(
          "error",
          "Undo failed",
          err instanceof Error ? err.message : String(err),
        );
      }
    }
  },

  redo: async () => {
    const redoStack = get().redoStack;
    if (redoStack.length > 0) {
      const restored = redoStack[redoStack.length - 1];
      const current = cloneDirtyMap(get().dirtyPatches);
      set({
        dirtyPatches: restored,
        redoStack: redoStack.slice(0, -1),
        undoStack: [...get().undoStack.slice(-49), current],
      });
      return;
    }

    if (get().savedRedoCount > 0) {
      try {
        const report = await apiRedoLatestSaved(get().writePolicy);
        if (!report) return;
        const history = await apiListUndoHistory();
        set({
          savedUndoCount: history.filter((h) => !h.undone).length,
          savedRedoCount: history.filter((h) => h.undone).length,
        });
        const folder = get().folderPath.trim();
        if (folder && isTauriRuntime()) {
          await get().scanCurrentFolder(folder, get().recursive);
        }
        get().pushToast(
          "info",
          `Redid saved batch (${report.succeeded} file(s))`,
          `${report.wall_ms} ms`,
        );
      } catch (err) {
        get().pushToast(
          "error",
          "Redo failed",
          err instanceof Error ? err.message : String(err),
        );
      }
    }
  },

  saveDirty: async () => {
    const entries = Object.entries(get().dirtyPatches);
    if (entries.length === 0) {
      get().pushToast("info", "No unsaved changes");
      return;
    }
    set({ isSaving: true });
    try {
      const jobs = entries.map(([path, patch]) => ({ path, patch }));
      const report = await apiSaveMetadataBatch(jobs, get().writePolicy);

      const failedPaths = new Set(
        report.outcomes.filter((o) => o.error != null).map((o) => o.path),
      );

      const updatedPhotos = get().photos.map((photo) => {
        const patch = get().dirtyPatches[photo.path];
        if (!patch || failedPaths.has(photo.path)) return photo;
        const merged = applyPatchToRecord(photo, patch);
        const outcome = report.outcomes.find((o) => o.path === photo.path);
        if (outcome?.used_sidecar) {
          merged.has_sidecar_xmp = true;
          merged.sidecar_path = outcome.target_written;
        }
        return merged;
      });

      const remainingDirty: DirtyMap = {};
      for (const p of failedPaths) {
        if (get().dirtyPatches[p]) remainingDirty[p] = get().dirtyPatches[p];
      }

      const [telemetry, history] = await Promise.all([
        apiGetTelemetry(),
        apiListUndoHistory(),
      ]);
      set({
        photos: updatedPhotos,
        dirtyPatches: remainingDirty,
        undoStack: [],
        redoStack: [],
        savedUndoCount: history.filter((h) => !h.undone).length,
        savedRedoCount: history.filter((h) => h.undone).length,
        isSaving: false,
        telemetry: {
          ...telemetry,
          last_save_files: report.succeeded,
          last_save_ms: report.wall_ms,
          last_save_files_per_sec:
            report.wall_ms > 0 ? Math.round((report.succeeded / report.wall_ms) * 1000) : report.succeeded * 1000,
          last_save_bytes: report.total_bytes_written,
        },
      });

      if (report.failed > 0) {
        get().pushToast(
          "warning",
          `Saved ${report.succeeded}/${report.total} files (${report.failed} failed)`,
          `${report.wall_ms} ms`,
        );
      } else {
        const fps =
          report.wall_ms > 0
            ? Math.round((report.succeeded / report.wall_ms) * 1000)
            : report.succeeded * 1000;
        get().pushToast(
          "success",
          `Saved ${report.succeeded} file(s) in ${report.wall_ms} ms`,
          `${fps.toLocaleString()} files/s · lossless metadata write`,
        );
      }
    } catch (err) {
      set({ isSaving: false });
      get().pushToast(
        "error",
        "Batch save failed",
        err instanceof Error ? err.message : String(err),
      );
    }
  },

  setWritePolicy: (partial) =>
    set({ writePolicy: { ...get().writePolicy, ...partial } }),

  reverseGeocodeTarget: async (overridePaths) => {
    const effective = getEffectivePhotos(get().photos, get().dirtyPatches);
    const targetPaths =
      overridePaths ??
      (get().selectedPaths.length > 0
        ? get().selectedPaths
        : effective.filter((p) => p.geo != null).map((p) => p.path));

    const targets = effective.filter((p) => targetPaths.includes(p.path) && p.geo != null);
    if (targets.length === 0) {
      get().pushToast(
        "warning",
        "No geotagged photos in selection",
        "Assign GPS coordinates on the map or via GPX sync first.",
      );
      return;
    }

    try {
      const t0 = performance.now();
      const coords: Array<[number, number]> = targets.map((p) => [p.geo!.lat, p.geo!.lon]);
      const places = await apiReverseGeocodeBatch(coords);
      const elapsedMs = performance.now() - t0;

      const patchEntries: Array<{ path: string; patch: MetadataPatch }> = [];
      let matched = 0;
      places.forEach((place, i) => {
        if (!place) return;
        matched++;
        patchEntries.push({
          path: targets[i].path,
          patch: {
            city: { op: "set", value: place.name },
            state: place.admin1_name ? { op: "set", value: place.admin1_name } : { op: "unchanged" },
            country: { op: "set", value: place.country_name },
            country_code: { op: "set", value: place.country_code },
            altitude_m:
              targets[i].geo?.altitude_m == null && place.elevation_m != null
                ? { op: "set", value: place.elevation_m }
                : { op: "unchanged" },
          },
        });
      });

      get().patchMultipleDistinct(patchEntries);
      get().pushToast(
        "success",
        `Offline reverse geocoded ${matched} photo(s)`,
        `Completed in ${elapsedMs.toFixed(1)} ms (local KD-Tree index)`,
      );
    } catch (err) {
      get().pushToast(
        "error",
        "Reverse geocoding failed",
        err instanceof Error ? err.message : String(err),
      );
    }
  },

  lookupElevationTarget: async (overridePaths) => {
    const effective = getEffectivePhotos(get().photos, get().dirtyPatches);
    const targetPaths = overridePaths ?? get().selectedPaths;
    const targets = effective.filter((p) => targetPaths.includes(p.path) && p.geo != null);
    if (targets.length === 0) return;

    try {
      const coords: Array<[number, number]> = targets.map((p) => [p.geo!.lat, p.geo!.lon]);
      const eles = await apiLookupElevationBatch(coords);
      const entries: Array<{ path: string; patch: MetadataPatch }> = [];
      eles.forEach((ele, idx) => {
        if (ele != null) {
          entries.push({
            path: targets[idx].path,
            patch: { altitude_m: { op: "set", value: Math.round(ele * 10) / 10 } },
          });
        }
      });
      get().patchMultipleDistinct(entries);
      get().pushToast("success", `Updated elevation for ${entries.length} photo(s)`);
    } catch (err) {
      get().pushToast(
        "error",
        "Elevation lookup failed",
        err instanceof Error ? err.message : String(err),
      );
    }
  },

  pickAndLoadTracks: async () => {
    try {
      const files = await openTrackFilesDialog();
      if (files.length === 0) return;
      const loaded = await apiLoadTracks(files);
      const existingIds = new Set(get().tracks.map((t) => t.id));
      const merged = [
        ...get().tracks,
        ...loaded.filter((t) => !existingIds.has(t.id)),
      ];
      set({ tracks: merged });
      get().pushToast(
        "success",
        `Loaded ${loaded.length} GPS track(s)`,
        `${loaded.reduce((sum, t) => sum + t.point_count, 0).toLocaleString()} track points`,
      );
    } catch (err) {
      get().pushToast(
        "error",
        "Failed to load GPS track",
        err instanceof Error ? err.message : String(err),
      );
    }
  },

  toggleTrackVisibility: (id) => {
    const next = { ...get().hiddenTrackIds };
    next[id] = !next[id];
    set({ hiddenTrackIds: next });
  },

  removeTrack: (id) => {
    set({ tracks: get().tracks.filter((t) => t.id !== id) });
  },

  runBuddySync: async () => {
    const folder = get().folderPath;
    if (!folder) {
      get().pushToast("warning", "Open a folder first to run RAW ↔ JPEG Buddy Sync");
      return;
    }
    try {
      const opts: BuddySyncOptions = {
        match_prefix_len: null,
        require_same_date: false,
        direction: "bidirectional_newest",
      };
      const report = await apiSyncBuddyFolder(folder, get().recursive, opts);
      await get().scanCurrentFolder(folder, get().recursive);
      get().pushToast(
        "success",
        `Buddy Sync complete: ${report.synced_count} paired file(s) synced`,
        `${report.pairs_found} RAW↔JPEG pairs found in ${report.elapsed_ms} ms`,
      );
    } catch (err) {
      get().pushToast(
        "error",
        "Buddy Sync failed",
        err instanceof Error ? err.message : String(err),
      );
    }
  },

  runExport: async (format) => {
    const effective = getEffectivePhotos(get().photos, get().dirtyPatches);
    const chosenPaths =
      get().selectedPaths.length > 0
        ? get().selectedPaths
        : effective.filter((p) => p.geo != null).map((p) => p.path);

    if (chosenPaths.length === 0) {
      get().pushToast("warning", "No geotagged photos to export");
      return;
    }
    try {
      const outPath = await saveExportDialog(format);
      if (!outPath) return;
      const res = await apiExportPhotos(chosenPaths, format, outPath);
      get().pushToast(
        "success",
        `Exported ${res.exported} photo(s) to ${format.toUpperCase()}`,
        res.output_path,
      );
    } catch (err) {
      get().pushToast(
        "error",
        "Export failed",
        err instanceof Error ? err.message : String(err),
      );
    }
  },

  addFavoriteFromActive: async (name) => {
    const activePath = get().activePath;
    const effective = getEffectivePhotos(get().photos, get().dirtyPatches);
    const photo = activePath ? effective.find((p) => p.path === activePath) : null;
    if (!photo?.geo) {
      get().pushToast("warning", "Select a geotagged photo to save as favorite");
      return;
    }
    const fav: FavoriteLocation = {
      id: `fav-${Date.now()}`,
      name: name.trim() || photo.location.city || photo.file_name,
      lat: photo.geo.lat,
      lon: photo.geo.lon,
      altitude_m: photo.geo.altitude_m,
      radius_m: 300,
      sublocation: photo.location.sublocation,
      city: photo.location.city,
      state: photo.location.state,
      country: photo.location.country,
      country_code: photo.location.country_code,
    };
    const saved = await apiSaveFavorite(fav);
    set({ favorites: [...get().favorites, saved] });
    get().pushToast("success", `Saved favorite "${saved.name}"`);
  },

  applyFavoriteToSelected: (fav) => {
    const targets = get().selectedPaths;
    if (targets.length === 0) {
      get().pushToast("warning", "Select one or more photos first");
      return;
    }
    get().patchPaths(targets, {
      lat: { op: "set", value: fav.lat },
      lon: { op: "set", value: fav.lon },
      altitude_m: fav.altitude_m != null ? { op: "set", value: fav.altitude_m } : { op: "unchanged" },
      sublocation: fav.sublocation ? { op: "set", value: fav.sublocation } : { op: "unchanged" },
      city: fav.city ? { op: "set", value: fav.city } : { op: "unchanged" },
      state: fav.state ? { op: "set", value: fav.state } : { op: "unchanged" },
      country: fav.country ? { op: "set", value: fav.country } : { op: "unchanged" },
      country_code: fav.country_code ? { op: "set", value: fav.country_code } : { op: "unchanged" },
    });
    get().requestMapFocus(fav.lat, fav.lon, 13);
    get().pushToast("success", `Applied "${fav.name}" to ${targets.length} photo(s)`);
  },

  removeFavorite: async (id) => {
    await apiDeleteFavorite(id);
    set({ favorites: get().favorites.filter((f) => f.id !== id) });
  },

  addTemplateFromActive: async (name) => {
    const activePath = get().activePath;
    const effective = getEffectivePhotos(get().photos, get().dirtyPatches);
    const photo = activePath ? effective.find((p) => p.path === activePath) : null;
    if (!photo) {
      get().pushToast("warning", "Select a photo to capture as a template");
      return;
    }
    const tpl: MetadataTemplate = {
      id: `tpl-${Date.now()}`,
      name: name.trim() || `Template from ${photo.file_name}`,
      updated_at: new Date().toISOString(),
      patch: extractCopyablePatch(photo),
    };
    const saved = await apiSaveTemplate(tpl);
    set({ templates: [...get().templates, saved] });
    get().pushToast("success", `Saved template "${saved.name}"`);
  },

  applyTemplateToSelected: (tpl) => {
    const targets = get().selectedPaths;
    if (targets.length === 0) {
      get().pushToast("warning", "Select one or more photos first");
      return;
    }
    get().patchPaths(targets, tpl.patch);
    get().pushToast("success", `Applied template "${tpl.name}" to ${targets.length} photo(s)`);
  },

  removeTemplate: async (id) => {
    await apiDeleteTemplate(id);
    set({ templates: get().templates.filter((t) => t.id !== id) });
  },

  refreshTelemetry: async () => {
    const telemetry = await apiGetTelemetry();
    set({ telemetry });
  },

  clearCache: async () => {
    await apiClearThumbCache();
    await get().refreshTelemetry();
    get().pushToast("info", "Thumbnail cache cleared");
  },

  prewarmCurrentFolder: async () => {
    const paths = get().photos.map((p) => p.path);
    if (paths.length === 0) return;
    const res = await apiPrewarmThumbs(paths);
    await get().refreshTelemetry();
    get().pushToast(
      "success",
      `Prewarmed ${res.count.toLocaleString()} thumbnails`,
      `${res.elapsed_ms} ms across ${get().telemetry.threads} threads`,
    );
  },

  setThemeId: (themeId) => {
    const seeds = get().customSeeds;
    applyThemeToDocument(themeId, seeds);
    persistTheme(themeId, seeds);
    const currentStyle = get().mapStyleId;
    let nextMapStyle = currentStyle;
    if (themeId === "daylight" && currentStyle === "osm-dark") {
      nextMapStyle = "osm";
    } else if (themeId !== "daylight" && currentStyle === "osm") {
      nextMapStyle = "osm-dark";
    }
    set({ themeId, mapStyleId: nextMapStyle });
  },

  setCustomSeeds: (customSeeds) => {
    applyThemeToDocument("custom", customSeeds);
    persistTheme("custom", customSeeds);
    set({ themeId: "custom", customSeeds });
  },

  pushToast: (kind, title, detail) => {
    const id = `${Date.now()}-${Math.random().toString(36).slice(2, 7)}`;
    set({ toasts: [...get().toasts.slice(-3), { id, kind, title, detail }] });
    window.setTimeout(() => {
      set({ toasts: get().toasts.filter((t) => t.id !== id) });
    }, 4200);
  },

  dismissToast: (id) => {
    set({ toasts: get().toasts.filter((t) => t.id !== id) });
  },
}));
