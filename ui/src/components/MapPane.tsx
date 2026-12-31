import React, { useEffect, useMemo, useRef, useState } from "react";
import maplibregl from "maplibre-gl";
import {
  Crosshair,
  Layers,
  LocateFixed,
  MapPin,
  Maximize,
  Navigation,
  X,
} from "lucide-react";
import { computeHorizontalFovDeg, parseSmartCoordinates } from "../lib/format";
import {
  getEffectivePhotos,
  useAppStore,
  type MapStyleId,
} from "../store/useAppStore";

const MAP_STYLES: Record<
  MapStyleId,
  {
    label: string;
    tiles: string[];
    attribution: string;
    maxzoom: number;
    paint?: maplibregl.RasterLayerSpecification["paint"];
  }
> = {
  "esri-sat": {
    label: "Satellite",
    tiles: [
      "https://server.arcgisonline.com/ArcGIS/rest/services/World_Imagery/MapServer/tile/{z}/{y}/{x}",
    ],
    attribution: "Tiles © Esri — Maxar, Earthstar Geographics",
    maxzoom: 18,
  },
  osm: {
    label: "OSM",
    tiles: ["https://tile.openstreetmap.org/{z}/{x}/{y}.png"],
    attribution: "© OpenStreetMap contributors",
    maxzoom: 19,
  },
  "osm-dark": {
    label: "Dark OSM",
    tiles: ["https://tile.openstreetmap.org/{z}/{x}/{y}.png"],
    attribution: "© OpenStreetMap contributors",
    maxzoom: 19,
    paint: {
      "raster-saturation": -0.65,
      "raster-brightness-min": 0.06,
      "raster-brightness-max": 0.62,
      "raster-contrast": 0.18,
    },
  },
  opentopo: {
    label: "Topo",
    tiles: ["https://a.tile.opentopomap.org/{z}/{x}/{y}.png"],
    attribution: "© OpenStreetMap contributors, SRTM | © OpenTopoMap",
    maxzoom: 17,
  },
};

function buildRasterStyle(styleId: MapStyleId): maplibregl.StyleSpecification {
  const def = MAP_STYLES[styleId];
  return {
    version: 8,
    sources: {
      basemap: {
        type: "raster",
        tiles: def.tiles,
        tileSize: 256,
        attribution: def.attribution,
        maxzoom: def.maxzoom,
      },
    },
    layers: [
      {
        id: "basemap-layer",
        type: "raster",
        source: "basemap",
        ...(def.paint ? { paint: def.paint } : {}),
      },
    ],
  };
}

function createFovConeImageData(): ImageData {
  const size = 128;
  const canvas = document.createElement("canvas");
  canvas.width = size;
  canvas.height = size;
  const ctx = canvas.getContext("2d");
  if (!ctx) return new ImageData(size, size);

  const cx = size / 2;
  const cy = size / 2;
  const radius = size * 0.46;
  // Cone points UP (North = 0 degrees), spans ~56 degrees wide
  const halfAngle = (28 * Math.PI) / 180;
  const startAngle = -Math.PI / 2 - halfAngle;
  const endAngle = -Math.PI / 2 + halfAngle;

  const grad = ctx.createRadialGradient(cx, cy, 4, cx, cy, radius);
  grad.addColorStop(0, "rgba(56, 189, 248, 0.72)");
  grad.addColorStop(0.65, "rgba(56, 189, 248, 0.28)");
  grad.addColorStop(1, "rgba(56, 189, 248, 0.02)");

  ctx.beginPath();
  ctx.moveTo(cx, cy);
  ctx.arc(cx, cy, radius, startAngle, endAngle);
  ctx.closePath();
  ctx.fillStyle = grad;
  ctx.fill();

  ctx.beginPath();
  ctx.moveTo(cx, cy);
  ctx.lineTo(cx + Math.cos(startAngle) * radius, cy + Math.sin(startAngle) * radius);
  ctx.moveTo(cx, cy);
  ctx.lineTo(cx + Math.cos(endAngle) * radius, cy + Math.sin(endAngle) * radius);
  ctx.strokeStyle = "rgba(125, 211, 252, 0.85)";
  ctx.lineWidth = 1.6;
  ctx.stroke();

  return ctx.getImageData(0, 0, size, size);
}

const PHOTOS_SOURCE = "grs-photos";
const HIGHLIGHT_SOURCE = "grs-highlight";
const FOV_SOURCE = "grs-fov";
const TRACKS_SOURCE = "grs-tracks";

export const MapPane: React.FC = () => {
  const photos = useAppStore((s) => s.photos);
  const dirtyPatches = useAppStore((s) => s.dirtyPatches);
  const selectedPaths = useAppStore((s) => s.selectedPaths);
  const activePath = useAppStore((s) => s.activePath);
  const hoveredPath = useAppStore((s) => s.hoveredPath);
  const setHoveredPath = useAppStore((s) => s.setHoveredPath);
  const selectSingle = useAppStore((s) => s.selectSingle);

  const tracks = useAppStore((s) => s.tracks);
  const hiddenTrackIds = useAppStore((s) => s.hiddenTrackIds);
  const mapStyleId = useAppStore((s) => s.mapStyleId);
  const setMapStyleId = useAppStore((s) => s.setMapStyleId);
  const mapDisplayMode = useAppStore((s) => s.mapDisplayMode);
  const setMapDisplayMode = useAppStore((s) => s.setMapDisplayMode);
  const mapAssignMode = useAppStore((s) => s.mapAssignMode);
  const setMapAssignMode = useAppStore((s) => s.setMapAssignMode);
  const mapCenterRequest = useAppStore((s) => s.mapCenterRequest);
  const mapFitAllSeq = useAppStore((s) => s.mapFitAllSeq);
  const patchPaths = useAppStore((s) => s.patchPaths);
  const pushToast = useAppStore((s) => s.pushToast);

  const mapContainerRef = useRef<HTMLDivElement>(null);
  const mapRef = useRef<maplibregl.Map | null>(null);
  const dragMarkerRef = useRef<maplibregl.Marker | null>(null);
  const popupRef = useRef<maplibregl.Popup | null>(null);
  const [mapReady, setMapReady] = useState(false);

  // Accessible non-drag coordinate quick entry (WCAG 2.2 AA dragging-alternative)
  const [coordInputLat, setCoordInputLat] = useState("");
  const [coordInputLon, setCoordInputLon] = useState("");
  const [photoDragOverMap, setPhotoDragOverMap] = useState(false);

  const effectivePhotos = useMemo(
    () => getEffectivePhotos(photos, dirtyPatches),
    [photos, dirtyPatches],
  );
  const geotaggedPhotos = useMemo(
    () => effectivePhotos.filter((p) => p.geo != null),
    [effectivePhotos],
  );
  const selectedSet = useMemo(() => new Set(selectedPaths), [selectedPaths]);
  const activePhoto = useMemo(
    () => (activePath ? effectivePhotos.find((p) => p.path === activePath) ?? null : null),
    [activePath, effectivePhotos],
  );

  // Keep latest state in refs for MapLibre event handlers
  const assignModeRef = useRef(mapAssignMode);
  assignModeRef.current = mapAssignMode;
  const selectedPathsRef = useRef(selectedPaths);
  selectedPathsRef.current = selectedPaths;
  const activePathRef = useRef(activePath);
  activePathRef.current = activePath;

  // Sync quick-entry coordinate fields with active photo
  useEffect(() => {
    if (activePhoto?.geo) {
      setCoordInputLat(activePhoto.geo.lat.toFixed(6));
      setCoordInputLon(activePhoto.geo.lon.toFixed(6));
    }
  }, [activePhoto?.path, activePhoto?.geo?.lat, activePhoto?.geo?.lon]);

  // Build GeoJSON collections (P0-3: base photosGeoJson omits hoveredPath & activePath so hover/focus NEVER re-tiles 50k points!)
  const photosGeoJson = useMemo<GeoJSON.FeatureCollection>(
    () => ({
      type: "FeatureCollection",
      features: geotaggedPhotos.map((p) => ({
        type: "Feature",
        geometry: {
          type: "Point",
          coordinates: [p.geo!.lon, p.geo!.lat],
        },
        properties: {
          path: p.path,
          file_name: p.file_name,
          city: p.location.city ?? "",
          dirty: p.path in dirtyPatches ? 1 : 0,
          selected: selectedSet.has(p.path) ? 1 : 0,
        },
      })),
    }),
    [geotaggedPhotos, dirtyPatches, selectedSet],
  );

  // Tiny 0-2 feature overlay source for instant 120 FPS active & hover glow rings
  const highlightGeoJson = useMemo<GeoJSON.FeatureCollection>(() => {
    const features: GeoJSON.Feature[] = [];
    const seen = new Set<string>();
    const addPath = (path: string | null, isActive: boolean, isHovered: boolean) => {
      if (!path || seen.has(path)) return;
      const p = geotaggedPhotos.find((item) => item.path === path);
      if (!p?.geo) return;
      seen.add(path);
      features.push({
        type: "Feature",
        geometry: {
          type: "Point",
          coordinates: [p.geo.lon, p.geo.lat],
        },
        properties: {
          path: p.path,
          dirty: p.path in dirtyPatches ? 1 : 0,
          active: isActive ? 1 : 0,
          hovered: isHovered ? 1 : 0,
        },
      });
    };
    if (activePath) addPath(activePath, true, hoveredPath === activePath);
    if (hoveredPath && hoveredPath !== activePath) addPath(hoveredPath, false, true);
    return { type: "FeatureCollection", features };
  }, [geotaggedPhotos, dirtyPatches, activePath, hoveredPath]);

  const fovGeoJson = useMemo<GeoJSON.FeatureCollection>(
    () => ({
      type: "FeatureCollection",
      features: geotaggedPhotos
        .filter((p) => p.geo?.heading_deg != null)
        .map((p) => {
          const fovDeg = computeHorizontalFovDeg(p.camera) ?? 55;
          const isFocus = p.path === activePath || selectedSet.has(p.path);
          return {
            type: "Feature",
            geometry: {
              type: "Point",
              coordinates: [p.geo!.lon, p.geo!.lat],
            },
            properties: {
              path: p.path,
              bearing: p.geo!.heading_deg!,
              scale: Math.max(0.45, Math.min(1.25, (fovDeg / 65) * (isFocus ? 1.05 : 0.7))),
              focused: isFocus ? 1 : 0,
            },
          };
        }),
    }),
    [geotaggedPhotos, activePath, selectedSet],
  );

  const tracksGeoJson = useMemo<GeoJSON.FeatureCollection>(
    () => ({
      type: "FeatureCollection",
      features: tracks
        .filter((t) => !hiddenTrackIds[t.id])
        .flatMap((t) =>
          t.segments
            .filter((seg) => seg.points.length >= 2)
            .map((seg) => ({
              type: "Feature" as const,
              geometry: {
                type: "LineString" as const,
                coordinates: seg.points.map((pt) => [pt.lon, pt.lat]),
              },
              properties: {
                id: t.id,
                name: t.name,
                color: t.color,
              },
            })),
        ),
    }),
    [tracks, hiddenTrackIds],
  );

  const latestDataRef = useRef({
    photosGeoJson,
    highlightGeoJson,
    fovGeoJson,
    tracksGeoJson,
    mapDisplayMode,
  });
  latestDataRef.current = {
    photosGeoJson,
    highlightGeoJson,
    fovGeoJson,
    tracksGeoJson,
    mapDisplayMode,
  };

  const installCustomLayers = (map: maplibregl.Map, clustered: boolean) => {
    if (!map.hasImage("fov-cone")) {
      map.addImage("fov-cone", createFovConeImageData(), { pixelRatio: 2 });
    }

    // Remove existing layers/sources if rebuilding (e.g., cluster mode switch)
    const layerIds = [
      "grs-photo-hover-ring",
      "grs-photo-highlight-dot",
      "grs-photo-active-ring",
      "grs-photo-dots",
      "grs-cluster-count",
      "grs-clusters",
      "grs-fov-cones",
      "grs-tracks-line",
      "grs-tracks-casing",
    ];
    for (const id of layerIds) {
      if (map.getLayer(id)) map.removeLayer(id);
    }
    for (const src of [HIGHLIGHT_SOURCE, PHOTOS_SOURCE, FOV_SOURCE, TRACKS_SOURCE]) {
      if (map.getSource(src)) map.removeSource(src);
    }

    const {
      photosGeoJson: pData,
      highlightGeoJson: hData,
      fovGeoJson: fData,
      tracksGeoJson: tData,
    } = latestDataRef.current;

    map.addSource(TRACKS_SOURCE, { type: "geojson", data: tData });
    map.addSource(FOV_SOURCE, { type: "geojson", data: fData });
    map.addSource(PHOTOS_SOURCE, {
      type: "geojson",
      data: pData,
      cluster: clustered,
      clusterMaxZoom: 13,
      clusterRadius: 46,
    });
    map.addSource(HIGHLIGHT_SOURCE, { type: "geojson", data: hData });

    // 1. GPX Tracks casing + core line
    map.addLayer({
      id: "grs-tracks-casing",
      type: "line",
      source: TRACKS_SOURCE,
      layout: { "line-cap": "round", "line-join": "round" },
      paint: {
        "line-color": "rgba(9, 9, 11, 0.72)",
        "line-width": 5,
      },
    });
    map.addLayer({
      id: "grs-tracks-line",
      type: "line",
      source: TRACKS_SOURCE,
      layout: { "line-cap": "round", "line-join": "round" },
      paint: {
        "line-color": ["coalesce", ["get", "color"], "#38BDF8"],
        "line-width": 2.6,
        "line-opacity": 0.92,
      },
    });

    // 2. Camera FOV Azimuth Heading Cones
    map.addLayer({
      id: "grs-fov-cones",
      type: "symbol",
      source: FOV_SOURCE,
      layout: {
        "icon-image": "fov-cone",
        "icon-size": ["get", "scale"],
        "icon-rotate": ["get", "bearing"],
        "icon-rotation-alignment": "map",
        "icon-pitch-alignment": "map",
        "icon-allow-overlap": true,
        "icon-ignore-placement": true,
      },
      paint: {
        "icon-opacity": ["case", ["==", ["get", "focused"], 1], 0.95, 0.42],
      },
    });

    // 3. Clusters (only active when cluster mode enabled)
    if (clustered) {
      map.addLayer({
        id: "grs-clusters",
        type: "circle",
        source: PHOTOS_SOURCE,
        filter: ["has", "point_count"],
        paint: {
          "circle-color": [
            "step",
            ["get", "point_count"],
            "#10B981",
            15,
            "#0EA5E9",
            100,
            "#F59E0B",
          ],
          "circle-radius": ["step", ["get", "point_count"], 16, 15, 20, 100, 26],
          "circle-stroke-width": 2,
          "circle-stroke-color": "#FFFFFF",
          "circle-opacity": 0.92,
        },
      });
      map.addLayer({
        id: "grs-cluster-count",
        type: "symbol",
        source: PHOTOS_SOURCE,
        filter: ["has", "point_count"],
        layout: {
          "text-field": ["get", "point_count_abbreviated"],
          "text-size": 11,
          "text-font": ["Open Sans Bold", "Arial Unicode MS Bold"],
        },
        paint: {
          "text-color": "#09090B",
        },
      });
    }

    // 4. GeoSetter-style Crisp Colored Dots (All visible immediately!)
    map.addLayer({
      id: "grs-photo-dots",
      type: "circle",
      source: PHOTOS_SOURCE,
      filter: clustered ? ["!", ["has", "point_count"]] : ["==", ["geometry-type"], "Point"],
      paint: {
        "circle-radius": ["case", ["==", ["get", "selected"], 1], 7.5, 6],
        "circle-color": ["case", ["==", ["get", "dirty"], 1], "#F59E0B", "#10B981"],
        "circle-stroke-width": ["case", ["==", ["get", "selected"], 1], 2.2, 1.5],
        "circle-stroke-color": ["case", ["==", ["get", "selected"], 1], "#E0F2FE", "#09090B"],
        "circle-opacity": 0.96,
      },
    });

    // 5. Dedicated 0-2 feature highlight halo + dot for Active & Hovered photo (works in both pins & clustered modes, zero 50k rebuild!)
    map.addLayer({
      id: "grs-photo-hover-ring",
      type: "circle",
      source: HIGHLIGHT_SOURCE,
      paint: {
        "circle-radius": 14,
        "circle-color": "rgba(56, 189, 248, 0.22)",
        "circle-stroke-width": 1.6,
        "circle-stroke-color": "#38BDF8",
      },
    });
    map.addLayer({
      id: "grs-photo-highlight-dot",
      type: "circle",
      source: HIGHLIGHT_SOURCE,
      paint: {
        "circle-radius": 8.5,
        "circle-color": [
          "case",
          ["==", ["get", "dirty"], 1],
          "#F59E0B",
          ["==", ["get", "active"], 1],
          "#38BDF8",
          "#10B981",
        ],
        "circle-stroke-width": 2.6,
        "circle-stroke-color": [
          "case",
          ["==", ["get", "active"], 1],
          "#FFFFFF",
          "#38BDF8",
        ],
        "circle-opacity": 1,
      },
    });
  };

  // Initialize MapLibre once
  useEffect(() => {
    const container = mapContainerRef.current;
    if (!container) return;

    const map = new maplibregl.Map({
      container,
      style: buildRasterStyle(mapStyleId),
      center: [6.8874, 45.8789],
      zoom: 5,
      keyboard: true,
      attributionControl: { compact: true },
    });

    map.addControl(new maplibregl.NavigationControl({ visualizePitch: true }), "top-right");
    map.addControl(new maplibregl.ScaleControl({ maxWidth: 100, unit: "metric" }), "bottom-left");

    const popup = new maplibregl.Popup({
      closeButton: false,
      closeOnClick: false,
      offset: 12,
    });
    popupRef.current = popup;

    map.on("style.load", () => {
      installCustomLayers(map, latestDataRef.current.mapDisplayMode === "clustered");
      setMapReady(true);
    });

    // Click on photo pin -> select photo
    map.on("click", "grs-photo-dots", (e) => {
      if (assignModeRef.current) return;
      const feature = e.features?.[0];
      const path = feature?.properties?.path as string | undefined;
      if (path) {
        selectSingle(path);
      }
    });

    // Click on cluster -> zoom into cluster
    map.on("click", "grs-clusters", async (e) => {
      const feature = e.features?.[0];
      const clusterId = feature?.properties?.cluster_id as number | undefined;
      const source = map.getSource(PHOTOS_SOURCE) as maplibregl.GeoJSONSource | undefined;
      if (clusterId != null && source && feature?.geometry.type === "Point") {
        try {
          const zoom = await source.getClusterExpansionZoom(clusterId);
          map.easeTo({
            center: feature.geometry.coordinates as [number, number],
            zoom,
            duration: 320,
          });
        } catch {
          // ignore
        }
      }
    });

    // Hover on map pin -> highlight card/row in PhotoGrid + safe DOM tooltip (BUG-5: no setHTML!)
    map.on("mouseenter", "grs-photo-dots", (e) => {
      if (!assignModeRef.current) map.getCanvas().style.cursor = "pointer";
      const feature = e.features?.[0];
      const path = feature?.properties?.path as string | undefined;
      const fileName = feature?.properties?.file_name as string | undefined;
      const city = feature?.properties?.city as string | undefined;
      if (path) {
        setHoveredPath(path);
        if (feature?.geometry.type === "Point") {
          const coords = feature.geometry.coordinates as [number, number];
          const rootEl = document.createElement("div");
          const titleEl = document.createElement("div");
          titleEl.style.fontWeight = "600";
          titleEl.textContent = fileName ?? "";
          rootEl.appendChild(titleEl);
          if (city) {
            const subEl = document.createElement("div");
            subEl.style.opacity = "0.75";
            subEl.style.fontSize = "11px";
            subEl.textContent = city;
            rootEl.appendChild(subEl);
          }
          popup.setLngLat(coords).setDOMContent(rootEl).addTo(map);
        }
      }
    });

    map.on("mouseleave", "grs-photo-dots", () => {
      map.getCanvas().style.cursor = assignModeRef.current ? "crosshair" : "";
      setHoveredPath(null);
      popup.remove();
    });

    // Click on map in "Assign coordinates" mode
    map.on("click", (e) => {
      if (!assignModeRef.current) return;
      const targets =
        selectedPathsRef.current.length > 0
          ? selectedPathsRef.current
          : activePathRef.current
            ? [activePathRef.current]
            : [];
      if (targets.length === 0) {
        pushToast("warning", "Select one or more photos to assign coordinates");
        return;
      }
      const lat = Number(e.lngLat.lat.toFixed(6));
      const lon = Number(e.lngLat.lng.toFixed(6));
      patchPaths(targets, {
        lat: { op: "set", value: lat },
        lon: { op: "set", value: lon },
      });
      pushToast(
        "success",
        `Assigned GPS to ${targets.length} photo(s)`,
        `${lat.toFixed(6)}, ${lon.toFixed(6)}`,
      );
      setMapAssignMode(false);
    });

    mapRef.current = map;

    const ro = new ResizeObserver(() => {
      map.resize();
    });
    ro.observe(container);

    return () => {
      ro.disconnect();
      dragMarkerRef.current?.remove();
      dragMarkerRef.current = null;
      popup.remove();
      map.remove();
      mapRef.current = null;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // Switch basemap style cleanly
  useEffect(() => {
    const map = mapRef.current;
    if (!map || !mapReady) return;
    map.setStyle(buildRasterStyle(mapStyleId));
    // style.load event re-installs layers
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [mapStyleId]);

  // Switch Pins vs Clustered mode cleanly
  useEffect(() => {
    const map = mapRef.current;
    if (!map || !mapReady || !map.isStyleLoaded()) return;
    installCustomLayers(map, mapDisplayMode === "clustered");
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [mapDisplayMode]);

  // Split per-source GeoJSON updates so hover/active never re-uploads 50k pins or 50k track points!
  useEffect(() => {
    const map = mapRef.current;
    if (!map || !mapReady) return;
    (map.getSource(PHOTOS_SOURCE) as maplibregl.GeoJSONSource | undefined)?.setData(photosGeoJson);
  }, [photosGeoJson, mapReady]);

  useEffect(() => {
    const map = mapRef.current;
    if (!map || !mapReady) return;
    (map.getSource(HIGHLIGHT_SOURCE) as maplibregl.GeoJSONSource | undefined)?.setData(highlightGeoJson);
  }, [highlightGeoJson, mapReady]);

  useEffect(() => {
    const map = mapRef.current;
    if (!map || !mapReady) return;
    (map.getSource(FOV_SOURCE) as maplibregl.GeoJSONSource | undefined)?.setData(fovGeoJson);
  }, [fovGeoJson, mapReady]);

  useEffect(() => {
    const map = mapRef.current;
    if (!map || !mapReady) return;
    (map.getSource(TRACKS_SOURCE) as maplibregl.GeoJSONSource | undefined)?.setData(tracksGeoJson);
  }, [tracksGeoJson, mapReady]);

  // Cursor hint when Assign Mode toggles
  useEffect(() => {
    const map = mapRef.current;
    if (!map) return;
    map.getCanvas().style.cursor = mapAssignMode ? "crosshair" : "";
  }, [mapAssignMode]);

  // Draggable Marker for active geotagged photo
  useEffect(() => {
    const map = mapRef.current;
    if (!map || !mapReady) return;

    if (!activePhoto?.geo) {
      dragMarkerRef.current?.remove();
      dragMarkerRef.current = null;
      return;
    }

    if (!dragMarkerRef.current) {
      const el = document.createElement("div");
      el.setAttribute("title", "Drag to reposition selected photo(s)");
      el.style.width = "20px";
      el.style.height = "20px";
      el.style.borderRadius = "9999px";
      el.style.border = "2.5px solid #FFFFFF";
      el.style.background = "rgba(14, 165, 233, 0.92)";
      el.style.boxShadow = "0 0 0 3px rgba(14, 165, 233, 0.35), 0 4px 10px rgba(0,0,0,0.45)";
      el.style.cursor = "grab";

      const marker = new maplibregl.Marker({ element: el, draggable: true })
        .setLngLat([activePhoto.geo.lon, activePhoto.geo.lat])
        .addTo(map);

      marker.on("dragend", () => {
        const lngLat = marker.getLngLat();
        const targets =
          selectedPathsRef.current.length > 0
            ? selectedPathsRef.current
            : activePathRef.current
              ? [activePathRef.current]
              : [];
        if (targets.length === 0) return;
        const lat = Number(lngLat.lat.toFixed(6));
        const lon = Number(lngLat.lng.toFixed(6));
        patchPaths(targets, {
          lat: { op: "set", value: lat },
          lon: { op: "set", value: lon },
        });
        pushToast(
          "info",
          `Moved ${targets.length} photo(s)`,
          `${lat.toFixed(6)}, ${lon.toFixed(6)}`,
        );
      });

      dragMarkerRef.current = marker;
    } else {
      dragMarkerRef.current.setLngLat([activePhoto.geo.lon, activePhoto.geo.lat]);
    }
  }, [activePhoto?.path, activePhoto?.geo?.lat, activePhoto?.geo?.lon, mapReady, patchPaths, pushToast]);

  // Honor explicit focus requests
  useEffect(() => {
    const map = mapRef.current;
    if (!map || !mapCenterRequest) return;
    map.easeTo({
      center: [mapCenterRequest.lon, mapCenterRequest.lat],
      zoom: mapCenterRequest.zoom ?? Math.max(map.getZoom(), 11),
      duration: 360,
    });
  }, [mapCenterRequest]);

  // Fit bounds across all geotagged photos when folder opens or user clicks Fit All
  const fitAllPhotos = () => {
    const map = mapRef.current;
    if (!map || geotaggedPhotos.length === 0) return;
    if (geotaggedPhotos.length === 1) {
      const g = geotaggedPhotos[0].geo!;
      map.easeTo({ center: [g.lon, g.lat], zoom: 12, duration: 360 });
      return;
    }
    const bounds = new maplibregl.LngLatBounds();
    for (const p of geotaggedPhotos) {
      bounds.extend([p.geo!.lon, p.geo!.lat]);
    }
    map.fitBounds(bounds, { padding: 48, maxZoom: 14, duration: 400 });
  };

  useEffect(() => {
    if (mapReady && mapFitAllSeq > 0) {
      fitAllPhotos();
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [mapFitAllSeq, mapReady]);

  // Escape exits Assign Mode
  useEffect(() => {
    if (!mapAssignMode) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") setMapAssignMode(false);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [mapAssignMode, setMapAssignMode]);

  const handleQuickCoordPaste = (e: React.ClipboardEvent<HTMLInputElement>) => {
    const pasted = e.clipboardData.getData("text");
    const parsed = parseSmartCoordinates(pasted);
    if (!parsed) return;
    e.preventDefault();
    setCoordInputLat(parsed.lat.toFixed(6));
    setCoordInputLon(parsed.lon.toFixed(6));
    mapRef.current?.easeTo({
      center: [parsed.lon, parsed.lat],
      zoom: Math.max(mapRef.current.getZoom(), 13),
      duration: 320,
    });
    const targets = selectedPaths.length > 0 ? selectedPaths : activePath ? [activePath] : [];
    if (targets.length > 0) {
      patchPaths(targets, {
        lat: { op: "set", value: parsed.lat },
        lon: { op: "set", value: parsed.lon },
      });
      pushToast(
        "success",
        `Smart-pasted GPS to ${targets.length} item(s)`,
        `${parsed.lat.toFixed(6)}, ${parsed.lon.toFixed(6)}`,
      );
    }
  };

  const handlePhotoDragOver = (e: React.DragEvent<HTMLDivElement>) => {
    if (e.dataTransfer.types.includes("application/x-grs-paths")) {
      e.preventDefault();
      e.dataTransfer.dropEffect = "link";
      setPhotoDragOverMap(true);
    }
  };

  const handlePhotoDropOnMap = (e: React.DragEvent<HTMLDivElement>) => {
    const raw = e.dataTransfer.getData("application/x-grs-paths");
    setPhotoDragOverMap(false);
    if (!raw || !mapRef.current || !mapContainerRef.current) return;
    e.preventDefault();
    e.stopPropagation();

    let paths: string[] = [];
    try {
      const parsed = JSON.parse(raw) as unknown;
      if (Array.isArray(parsed)) {
        paths = parsed.filter((x): x is string => typeof x === "string");
      }
    } catch {
      return;
    }
    if (paths.length === 0) return;

    const rect = mapContainerRef.current.getBoundingClientRect();
    const x = e.clientX - rect.left;
    const y = e.clientY - rect.top;
    const lngLat = mapRef.current.unproject([x, y]);
    const lat = Number(lngLat.lat.toFixed(6));
    const lon = Number(lngLat.lng.toFixed(6));

    patchPaths(paths, {
      lat: { op: "set", value: lat },
      lon: { op: "set", value: lon },
    });
    pushToast(
      "success",
      `Dropped & geotagged ${paths.length} item(s)`,
      `${lat.toFixed(6)}, ${lon.toFixed(6)}`,
    );
  };

  const handleManualAssignSubmit = (e: React.FormEvent) => {
    e.preventDefault();
    const lat = Number.parseFloat(coordInputLat);
    const lon = Number.parseFloat(coordInputLon);
    if (Number.isNaN(lat) || Number.isNaN(lon) || lat < -90 || lat > 90 || lon < -180 || lon > 180) {
      pushToast("error", "Invalid coordinates", "Latitude must be -90..90 and Longitude -180..180.");
      return;
    }
    const targets = selectedPaths.length > 0 ? selectedPaths : activePath ? [activePath] : [];
    if (targets.length === 0) {
      pushToast("warning", "Select one or more photos first");
      return;
    }
    patchPaths(targets, {
      lat: { op: "set", value: Number(lat.toFixed(6)) },
      lon: { op: "set", value: Number(lon.toFixed(6)) },
    });
    mapRef.current?.easeTo({ center: [lon, lat], zoom: Math.max(mapRef.current.getZoom(), 12), duration: 300 });
    pushToast("success", `Assigned coordinates to ${targets.length} photo(s)`);
  };

  return (
    <section
      role="region"
      aria-label="Interactive photo location map"
      className="relative flex flex-col h-full min-h-0 border-l"
      style={{
        backgroundColor: "var(--bg)",
        borderColor: "var(--border)",
      }}
    >
      {/* Top Map Control Bar */}
      <div
        className="flex flex-wrap items-center justify-between gap-1.5 px-2.5 py-1.5 border-b shrink-0"
        style={{
          backgroundColor: "var(--surface)",
          borderColor: "var(--border-subtle)",
        }}
      >
        {/* Basemap style selector */}
        <div className="flex items-center gap-1 shrink-0" role="group" aria-label="Map basemap style">
          <Layers className="w-3.5 h-3.5 mr-0.5 shrink-0" strokeWidth={1.75} style={{ color: "var(--muted)" }} aria-hidden="true" />
          {(Object.keys(MAP_STYLES) as MapStyleId[]).map((id) => {
            const active = mapStyleId === id;
            return (
              <button
                key={id}
                type="button"
                onClick={() => setMapStyleId(id)}
                aria-pressed={active}
                className="px-2 py-0.5 rounded text-[11px] font-medium whitespace-nowrap shrink-0 grs-transition"
                style={{
                  backgroundColor: active ? "var(--primary-bg)" : "transparent",
                  color: active ? "var(--primary-text)" : "var(--muted)",
                  border: active ? "1px solid var(--primary)" : "1px solid transparent",
                }}
              >
                {MAP_STYLES[id].label}
              </button>
            );
          })}
        </div>

        {/* Display mode (All Pins vs Clustered) + Assign Mode + Fit All */}
        <div className="flex items-center gap-1.5 shrink-0">
          <div
            role="group"
            aria-label="Pin display mode"
            className="inline-flex rounded border overflow-hidden shrink-0"
            style={{ borderColor: "var(--border)", backgroundColor: "var(--bg)" }}
          >
            <button
              type="button"
              onClick={() => setMapDisplayMode("pins")}
              aria-pressed={mapDisplayMode === "pins"}
              title="Show every geotagged photo simultaneously as crisp colored dots"
              className="px-2 py-0.5 text-[10px] font-medium whitespace-nowrap grs-transition"
              style={{
                backgroundColor: mapDisplayMode === "pins" ? "var(--elevated)" : "transparent",
                color: mapDisplayMode === "pins" ? "var(--fg)" : "var(--muted)",
              }}
            >
              All Pins ({geotaggedPhotos.length})
            </button>
            <button
              type="button"
              onClick={() => setMapDisplayMode("clustered")}
              aria-pressed={mapDisplayMode === "clustered"}
              title="Cluster nearby dots for massive 10k+ photo folders"
              className="px-2 py-0.5 text-[10px] font-medium whitespace-nowrap border-l grs-transition"
              style={{
                borderColor: "var(--border)",
                backgroundColor: mapDisplayMode === "clustered" ? "var(--elevated)" : "transparent",
                color: mapDisplayMode === "clustered" ? "var(--fg)" : "var(--muted)",
              }}
            >
              Clustered
            </button>
          </div>

          <button
            type="button"
            onClick={() => setMapAssignMode(!mapAssignMode)}
            aria-pressed={mapAssignMode}
            disabled={selectedPaths.length === 0}
            className="inline-flex items-center gap-1 px-2 py-0.5 rounded text-[11px] font-medium whitespace-nowrap shrink-0 border grs-transition"
            style={{
              backgroundColor: mapAssignMode ? "var(--dirty)" : "var(--elevated)",
              borderColor: mapAssignMode ? "var(--dirty)" : "var(--border)",
              color: mapAssignMode ? "#111113" : "var(--fg)",
            }}
            title="Click anywhere on map to assign GPS coordinates to selected photo(s)"
          >
            <Crosshair className="w-3.5 h-3.5" strokeWidth={1.75} aria-hidden="true" />
            <span>Assign ({selectedPaths.length})</span>
          </button>

          <button
            type="button"
            onClick={fitAllPhotos}
            disabled={geotaggedPhotos.length === 0}
            aria-label="Fit all geotagged photos in map view"
            title="Fit all geotagged photos"
            className="p-1 rounded border grs-transition hover:bg-[var(--hover)]"
            style={{
              backgroundColor: "var(--elevated)",
              borderColor: "var(--border)",
              color: "var(--fg)",
            }}
          >
            <Maximize className="w-3.5 h-3.5" strokeWidth={1.75} aria-hidden="true" />
          </button>
        </div>
      </div>

      {/* WebGL2 Map Canvas (also drop target for dragging selected photos from PhotoGrid!) */}
      <div
        className="relative flex-1 min-h-[220px]"
        onDragOver={handlePhotoDragOver}
        onDragLeave={() => setPhotoDragOverMap(false)}
        onDrop={handlePhotoDropOnMap}
      >
        <div ref={mapContainerRef} className="w-full h-full" />

        {photoDragOverMap && (
          <div
            role="status"
            className="absolute inset-2 z-30 rounded-lg border-2 border-dashed flex items-center justify-center pointer-events-none"
            style={{
              borderColor: "var(--primary)",
              backgroundColor: "rgba(14, 165, 233, 0.14)",
            }}
          >
            <span
              className="px-3 py-1.5 rounded-md text-xs font-semibold border"
              style={{
                backgroundColor: "var(--surface)",
                borderColor: "var(--primary)",
                color: "var(--fg)",
                boxShadow: "var(--shadow-md)",
              }}
            >
              Drop to geotag at cursor position
            </span>
          </div>
        )}

        {/* Active Assign Mode Banner */}
        {mapAssignMode && (
          <div
            role="status"
            className="absolute top-3 left-1/2 -translate-x-1/2 z-20 flex items-center gap-2 px-3 py-1.5 rounded-md border text-xs font-medium"
            style={{
              backgroundColor: "var(--surface)",
              borderColor: "var(--dirty)",
              color: "var(--fg)",
              boxShadow: "var(--shadow-md)",
            }}
          >
            <Crosshair className="w-3.5 h-3.5" style={{ color: "var(--dirty)" }} aria-hidden="true" />
            <span>
              Click on the map to geotag{" "}
              <strong className="font-mono-num">{selectedPaths.length}</strong> selected photo(s)
            </span>
            <button
              type="button"
              onClick={() => setMapAssignMode(false)}
              aria-label="Cancel map assign mode"
              className="p-0.5 rounded hover:bg-[var(--hover)]"
              style={{ color: "var(--muted)" }}
            >
              <X className="w-3.5 h-3.5" strokeWidth={2} aria-hidden="true" />
            </button>
          </div>
        )}

        {/* Map Legend Overlay (top-left so it never overlaps bottom-left scale bar or bottom-right attribution) */}
        <div
          className="absolute top-2.5 left-2.5 z-10 px-2 py-1 rounded border text-[10px] flex items-center gap-2.5 whitespace-nowrap pointer-events-none"
          style={{
            backgroundColor: "color-mix(in srgb, var(--surface) 88%, transparent)",
            borderColor: "var(--border)",
            color: "var(--muted)",
          }}
        >
          <span className="inline-flex items-center gap-1">
            <span className="w-2 h-2 rounded-full" style={{ backgroundColor: "#10B981" }} aria-hidden="true" />
            Saved GPS
          </span>
          <span className="inline-flex items-center gap-1">
            <span className="w-2 h-2 rounded-full" style={{ backgroundColor: "#F59E0B" }} aria-hidden="true" />
            Modified
          </span>
          <span className="inline-flex items-center gap-1">
            <Navigation className="w-2.5 h-2.5" style={{ color: "#38BDF8" }} aria-hidden="true" />
            FOV Cone
          </span>
        </div>
      </div>

      {/* Accessible Keyboard / Non-Drag Coordinate Assignment Bar */}
      <form
        onSubmit={handleManualAssignSubmit}
        className="flex items-center gap-1.5 px-2.5 py-1.5 border-t text-xs shrink-0 overflow-x-auto"
        style={{
          backgroundColor: "var(--surface)",
          borderColor: "var(--border-subtle)",
        }}
      >
        <span className="inline-flex items-center gap-1 text-[11px] font-medium whitespace-nowrap shrink-0" style={{ color: "var(--muted)" }}>
          <LocateFixed className="w-3.5 h-3.5 shrink-0" strokeWidth={1.75} aria-hidden="true" />
          <span className="hidden xl:inline">Lat/Lon:</span>
        </span>
        <input
          type="text"
          value={coordInputLat}
          onChange={(e) => setCoordInputLat(e.target.value)}
          onPaste={handleQuickCoordPaste}
          placeholder="Lat / DMS / URL"
          aria-label="Manual latitude input (supports pasting decimal, DMS, or Google Maps URL)"
          className="w-28 min-w-[88px] flex-1 max-w-[140px] px-2 py-0.5 rounded border text-xs font-mono-num"
          style={{
            backgroundColor: "var(--bg)",
            borderColor: "var(--border)",
            color: "var(--fg)",
          }}
        />
        <input
          type="text"
          value={coordInputLon}
          onChange={(e) => setCoordInputLon(e.target.value)}
          onPaste={handleQuickCoordPaste}
          placeholder="6.887431"
          aria-label="Manual longitude input"
          className="w-24 min-w-[82px] flex-1 max-w-[120px] px-2 py-0.5 rounded border text-xs font-mono-num"
          style={{
            backgroundColor: "var(--bg)",
            borderColor: "var(--border)",
            color: "var(--fg)",
          }}
        />
        <button
          type="submit"
          disabled={selectedPaths.length === 0}
          className="inline-flex items-center gap-1 px-2 py-0.5 rounded text-[11px] font-medium whitespace-nowrap shrink-0 border grs-transition hover:bg-[var(--hover)]"
          style={{
            backgroundColor: "var(--elevated)",
            borderColor: "var(--border)",
            color: "var(--fg)",
          }}
        >
          <MapPin className="w-3 h-3 shrink-0" strokeWidth={1.75} aria-hidden="true" />
          <span>Tag {selectedPaths.length || 0}</span>
        </button>
      </form>
    </section>
  );
};
