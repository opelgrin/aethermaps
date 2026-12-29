import { memo, useCallback, useEffect, useImperativeHandle, useMemo, useRef, useState } from "react";

import type {
  DirtyPatch,
  GeoCropBounds,
  LayerId,
  RiverNetwork,
  ViewportBookmark,
} from "../bridge";
import { LAYER_SPECS, rasterAsFloat32 } from "../bridge";
import type { ActiveTool } from "../lib/hotkeys";
import { mapResolution, type RenderPreferences } from "../lib/renderQuality";
import { useMapInteraction } from "../hooks/useMapInteraction";
import type { ResolvedTheme } from "../lib/theme";
import {
  clampDistance3D,
  clampLatDeg,
  clampZoom2D,
  degreesPerPixel,
  distanceFromZoom2D,
  latLonToScreen2D,
  latLonToScreen3D,
  screenToLatLon2D,
  screenToLatLon3D,
  worldHalfSpan2D,
  wrapLonDeg,
  zoomFromDistance3D,
} from "../webgl/camera";
import { courseTo, KM_PER_DEG, type LatLon } from "../lib/globe";
import type { DrawPhase } from "../lib/plates";
import { presentClassIds } from "../lib/climateClasses";
import { useUnitSystem } from "../hooks/useUnitSystem";
import type { LayerShaderParams } from "../webgl/luts";
import { buildLayerLut, getLayerLegendLabels } from "../webgl/luts";
import { MapRenderer, type GpuCapabilities } from "../webgl/MapRenderer";
import { clampTextureDims } from "../webgl/textureScale";
import { DEFAULT_CAMERA_2D, DEFAULT_CAMERA_3D } from "../webgl/types";
import type {
  Camera2D,
  Camera3D,
  OverlayOptions,
  VectorFieldData,
  ViewMode,
} from "../webgl/types";
import { BrushRing, type BrushRingHandle } from "./BrushRing";
import { MapHudOverlay } from "./MapHudOverlay";
import { PlateHandles, type PlateHandlesProps } from "./plates/PlateHandles";

export interface HoverSample {
  lat: number;
  lon: number;
  value: number;
  elevationM: number | null;
}

export interface BrushStampEvent {
  lat: number;
  lon: number;
  strokeId: number;
  flattenAnchorM: number | null;
}

export interface ViewportCameraSnapshot {
  centerLatDeg: number;
  centerLonDeg: number;
  zoom: number;
  cropBounds: GeoCropBounds;
}

export interface GraphicsInfo extends GpuCapabilities {
  width: number;
  height: number;
  dpr: number;
  supersampling: number;
}

export interface WebGLMapCanvasHandle {
  zoomIn: () => void;
  zoomOut: () => void;
  resetCamera: () => void;
  applyElevationPatch: (patch: DirtyPatch) => void;
  captureCameraSnapshot: () => ViewportCameraSnapshot;
  jumpToBookmark: (bm: ViewportBookmark) => void;
}

/** Plates shown for editing in place of a data layer; the raster props then hold their preview. */
export interface PlateCanvasView extends PlateHandlesProps {
  /** Colours of the plate raster. */
  lut: LayerShaderParams;
  /** Boundary lines from `buildBoundaryGeometry`. */
  boundaries: Float32Array | null;
  legend: React.ReactNode;
  /** Set while the user can draw on the map, which then takes the place of panning. */
  onDraw: ((from: LatLon, to: LatLon, phase: DrawPhase) => void) | null;
  /** Size of the ring around the pointer that shows what a click would place; `null` for none. */
  pointerRadiusKm: number | null;
  /** `reachDeg` is how far from a boundary a click still means that boundary. */
  onClickMap: (point: { lat: number; lon: number }, reachDeg: number) => void;
}

interface WebGLMapCanvasProps {
  ref?: React.Ref<WebGLMapCanvasHandle>;
  viewMode: ViewMode;
  theme?: ResolvedTheme;
  rendering: RenderPreferences;
  timelinePlaying: boolean;
  onGraphicsInfo?: (info: GraphicsInfo | null) => void;
  activeTool: ActiveTool;
  brushRadiusKm: number;
  spacePanActive: boolean;
  layer: LayerId;
  month: number | null;
  editWidth: number;
  editHeight: number;
  dataWidth: number;
  dataHeight: number;
  elevationBuffer: Uint8Array | null;
  dataBuffer: Uint8Array | null;
  lakeMaskBuffer: Uint8Array | null;
  rivers: RiverNetwork | null;
  windField: VectorFieldData | null;
  oceanCurrentField: VectorFieldData | null;
  overlays: OverlayOptions;
  pinnedPoint: { lat: number; lon: number } | null;
  /** Optional left/right pixel insets so floating HUD controls never overlap floating panels. */
  hudInsetLeftPx?: number;
  hudInsetRightPx?: number;
  hudTransitionDisabled?: boolean;
  layerPopoverOpen?: boolean;
  layerPopoverContent?: React.ReactNode;
  onToggleLayerPopover?: () => void;
  onCloseLayerPopover?: () => void;
  /** Optional bottom-center slot (e.g. TimelineBar) laid out cleanly between Legend and Zoom HUD. */
  bottomCenterSlot?: React.ReactNode;
  /** Set while plates are being edited. */
  plateView?: PlateCanvasView | null;
  onHover: (sample: HoverSample | null) => void;
  onSelectPoint: (lat: number, lon: number) => void;
  onBrushStamp?: (stamp: BrushStampEvent) => void;
}

interface DragState {
  pointerId: number;
  mode: "pan" | "brush" | "line";
  /** Where a line starts and where it was last seen on the globe. */
  line: readonly [LatLon, LatLon] | null;
  strokeId: number;
  flattenAnchorM: number | null;
  /** Where the brush last changed the ground. */
  lastStamp: LatLon | null;
  startX: number;
  startY: number;
  lastX: number;
  lastY: number;
  movedPx: number;
}

/** A press that moves less than this is a click (`px`). */
const CLICK_SLOP_PX = 5;
/** Distance between the stamps of a stroke, as a share of the brush radius. */
const STAMP_STEP = 0.22;
const MIN_STAMP_STEP_PX = 4;
const DEG_TO_RAD = Math.PI / 180;
const RAD_TO_DEG = 180 / Math.PI;
/** Distance from a plate boundary at which a click still selects it. */
const BOUNDARY_REACH_PX = 9;

export const WebGLMapCanvas = memo(function WebGLMapCanvas({
  ref,
  viewMode,
  theme = "dark",
  rendering,
  timelinePlaying,
  onGraphicsInfo,
  activeTool,
  brushRadiusKm,
  spacePanActive,
  layer,
  month,
  editWidth,
  editHeight,
  dataWidth,
  dataHeight,
  elevationBuffer,
  dataBuffer,
  lakeMaskBuffer,
  rivers,
  windField,
  oceanCurrentField,
  overlays,
  pinnedPoint,
  hudInsetLeftPx = 12,
  hudInsetRightPx = 12,
  hudTransitionDisabled = false,
  layerPopoverOpen = false,
  layerPopoverContent,
  onToggleLayerPopover,
  onCloseLayerPopover,
  bottomCenterSlot,
  plateView = null,
  onHover,
  onSelectPoint,
  onBrushStamp,
}: WebGLMapCanvasProps) {
  const containerRef = useRef<HTMLDivElement | null>(null);
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const brushRingRef = useRef<BrushRingHandle | null>(null);
  const rendererRef = useRef<MapRenderer | null>(null);
  const canvasRectRef = useRef<DOMRect | null>(null);
  const dragRef = useRef<DragState | null>(null);
  const nextStrokeIdRef = useRef<number>(1);
  const frameRef = useRef<number | null>(null);

  const [viewport, setViewport] = useState<{ width: number; height: number; dpr: number }>({
    width: 0,
    height: 0,
    dpr: 1,
  });
  const [cam2d, setCam2d] = useState<Camera2D>(DEFAULT_CAMERA_2D);
  const [cam3d, setCam3d] = useState<Camera3D>(DEFAULT_CAMERA_3D);
  const [glError, setGlError] = useState<string | null>(null);
  const [gpuCaps, setGpuCaps] = useState<GpuCapabilities | null>(null);
  const [contextVersion, setContextVersion] = useState(0);
  const [isPanning, setIsPanning] = useState(false);

  const isBrushMode = activeTool !== "inspect" && !spacePanActive;
  const placedRadiusKm = spacePanActive ? null : (plateView?.pointerRadiusKm ?? null);
  const showsRing = isBrushMode || placedRadiusKm !== null;
  const unitSystem = useUnitSystem();
  const spec = LAYER_SPECS[layer];
  const layerLut = useMemo(() => buildLayerLut(layer, month !== null), [layer, month]);
  const lutPreview = plateView?.lut ?? layerLut;
  const dtype = plateView ? "u8" : spec.dtype;
  const legendLabels = useMemo(
    () => getLayerLegendLabels(layer, month !== null, unitSystem),
    [layer, month, unitSystem],
  );

  // Memoize typed-array views per buffer identity (zero allocations on 120 Hz pointermove)
  const elevView = useMemo(
    () =>
      elevationBuffer &&
      editWidth > 0 &&
      editHeight > 0 &&
      elevationBuffer.byteLength === editWidth * editHeight * 4
        ? rasterAsFloat32(elevationBuffer)
        : null,
    [elevationBuffer, editWidth, editHeight],
  );

  const dataView = useMemo(() => {
    if (!dataBuffer || dataWidth <= 0 || dataHeight <= 0) return null;
    if (dtype === "u8") {
      return dataBuffer.byteLength === dataWidth * dataHeight ? dataBuffer : null;
    }
    return dataBuffer.byteLength === dataWidth * dataHeight * 4
      ? rasterAsFloat32(dataBuffer)
      : null;
  }, [dataBuffer, dataWidth, dataHeight, dtype]);

  const classKey = useMemo(
    () =>
      !plateView && (layer === "biome" || layer === "koppen") && dataView instanceof Uint8Array
        ? { layer, presentIds: presentClassIds(dataView) }
        : null,
    [plateView, layer, dataView],
  );

  const { active, zoom: markZoom, startDrag, endDrag } = useMapInteraction();
  const renderingActive = active || timelinePlaying;
  const { width: pixelWidth, height: pixelHeight, supersampling } = gpuCaps
    ? mapResolution(viewport, gpuCaps, rendering, renderingActive)
    : { width: 0, height: 0, supersampling: 1 };
  const redrawRef = useRef<() => void>(() => {});

  // Plate edges follow the smooth boundary lines, whatever the preference for data layers.
  const classification = plateView ? "cartographic" : rendering.classification;
  const interactive =
    rendering.adaptive && renderingActive && classification === "cartographic";
  // Camera events and brush patches share one frame, using the latest committed view.
  const scheduleRedraw = useCallback(() => {
    if (frameRef.current !== null) return;
    frameRef.current = window.requestAnimationFrame(() => {
      frameRef.current = null;
      redrawRef.current();
    });
  }, []);

  const zoomStep = useCallback(
    (multiplier: number) => {
      markZoom();
      if (viewMode === "2d") {
        setCam2d((prev) => ({
          ...prev,
          zoom: clampZoom2D(prev.zoom * multiplier),
        }));
      } else {
        setCam3d((prev) => ({
          ...prev,
          distance: clampDistance3D(prev.distance / multiplier),
        }));
      }
    },
    [viewMode, markZoom],
  );

  const handleZoomIn = useCallback(() => zoomStep(1.45), [zoomStep]);
  const handleZoomOut = useCallback(() => zoomStep(1 / 1.45), [zoomStep]);

  const resetCamera = useCallback(() => {
    if (viewMode === "2d") {
      setCam2d(DEFAULT_CAMERA_2D);
    } else {
      setCam3d(DEFAULT_CAMERA_3D);
    }
  }, [viewMode]);

  const applyElevationPatch = useCallback(
    (patch: DirtyPatch) => {
      const renderer = rendererRef.current;
      if (!renderer) return;
      const { x, y, width, height } = patch.rect;
      if (
        editWidth <= 0 ||
        editHeight <= 0 ||
        x < 0 ||
        y < 0 ||
        width <= 0 ||
        height <= 0 ||
        x + width > editWidth ||
        y + height > editHeight ||
        patch.elevation.length !== width * height
      ) {
        return;
      }

      // Patch CPU elevation buffer in-place so hover readouts & Flatten anchor stay live
      if (elevView) {
        for (let dy = 0; dy < height; dy++) {
          const dstRow = (y + dy) * editWidth + x;
          const srcRow = dy * width;
          elevView.set(patch.elevation.subarray(srcRow, srcRow + width), dstRow);
        }
      }

      // Partial GPU texture upload via texSubImage2D + rAF-coalesced frame redraw
      renderer.updateElevationRect(x, y, width, height, patch.elevation, elevView ?? undefined);
      scheduleRedraw();
    },
    [editHeight, editWidth, elevView, scheduleRedraw],
  );

  const captureCameraSnapshot = useCallback((): ViewportCameraSnapshot => {
    const aspect = viewport.height > 0 ? viewport.width / viewport.height : 2.0;
    const centerLat =
      viewMode === "3d" ? clampLatDeg(cam3d.pitch * RAD_TO_DEG, 85) : cam2d.centerLat;
    const centerLon =
      viewMode === "3d" ? wrapLonDeg(cam3d.yaw * RAD_TO_DEG) : cam2d.centerLon;
    const zoom =
      viewMode === "3d"
        ? zoomFromDistance3D(cam3d.distance)
        : cam2d.zoom;

    const { halfLonDeg, halfLatDeg } = worldHalfSpan2D(aspect, zoom);
    const latMin = Math.max(-90, centerLat - halfLatDeg);
    const latMax = Math.min(90, centerLat + halfLatDeg);
    let lonMin = -180;
    let lonMax = 180;
    if (halfLonDeg < 179.5) {
      lonMin = wrapLonDeg(centerLon - halfLonDeg);
      lonMax = wrapLonDeg(centerLon + halfLonDeg);
    }
    return {
      centerLatDeg: centerLat,
      centerLonDeg: centerLon,
      zoom,
      cropBounds: {
        lat_min_deg: Number(latMin.toFixed(2)),
        lat_max_deg: Number(latMax.toFixed(2)),
        lon_min_deg: Number(lonMin.toFixed(2)),
        lon_max_deg: Number(lonMax.toFixed(2)),
      },
    };
  }, [
    cam2d.centerLat,
    cam2d.centerLon,
    cam2d.zoom,
    cam3d.distance,
    cam3d.pitch,
    cam3d.yaw,
    viewMode,
    viewport.height,
    viewport.width,
  ]);

  const jumpToBookmark = useCallback((bm: ViewportBookmark) => {
    const centerLat = clampLatDeg(bm.center_lat_deg, 85);
    const centerLon = wrapLonDeg(bm.center_lon_deg);
    const zoom = clampZoom2D(bm.zoom);
    setCam2d({ centerLat, centerLon, zoom });
    setCam3d({
      yaw: centerLon * DEG_TO_RAD,
      pitch: Math.max(-1.45, Math.min(1.45, centerLat * DEG_TO_RAD)),
      distance: distanceFromZoom2D(zoom),
    });
  }, []);

  useImperativeHandle(
    ref,
    () => ({
      zoomIn: handleZoomIn,
      zoomOut: handleZoomOut,
      resetCamera,
      applyElevationPatch,
      captureCameraSnapshot,
      jumpToBookmark,
    }),
    [
      applyElevationPatch,
      captureCameraSnapshot,
      handleZoomIn,
      handleZoomOut,
      jumpToBookmark,
      resetCamera,
    ],
  );

  // Initialize single WebGL2 renderer + handle GPU context loss/restore cleanly
  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;

    const initRenderer = () => {
      try {
        rendererRef.current?.dispose();
        // `?glReadback=1` keeps the drawing buffer readable for Playwright pixel assertions.
        const preserveDrawingBuffer = new URLSearchParams(window.location.search).has("glReadback");
        const renderer = new MapRenderer(canvas, { preserveDrawingBuffer });
        rendererRef.current = renderer;
        setGpuCaps(renderer.getGpuCapabilities());
        setGlError(null);
        setContextVersion((v) => v + 1);
      } catch (err) {
        const msg = err instanceof Error ? err.message : String(err);
        queueMicrotask(() => setGlError(msg));
      }
    };

    const handleContextLost = (e: Event) => {
      e.preventDefault();
      rendererRef.current = null;
      setGpuCaps(null);
      setGlError("WebGL2 graphics context was lost — waiting for recovery…");
    };

    const handleContextRestored = () => {
      initRenderer();
    };

    canvas.addEventListener("webglcontextlost", handleContextLost);
    canvas.addEventListener("webglcontextrestored", handleContextRestored);
    initRenderer();

    return () => {
      canvas.removeEventListener("webglcontextlost", handleContextLost);
      canvas.removeEventListener("webglcontextrestored", handleContextRestored);
      if (frameRef.current !== null) {
        window.cancelAnimationFrame(frameRef.current);
        frameRef.current = null;
      }
      rendererRef.current?.dispose();
      rendererRef.current = null;
    };
  }, []);

  // Track container dimensions & devicePixelRatio changes cleanly (also refreshes cached rect)
  useEffect(() => {
    const container = containerRef.current;
    if (!container) return;

    const updateSize = () => {
      const rect = container.getBoundingClientRect();
      canvasRectRef.current = canvasRef.current?.getBoundingClientRect() ?? rect;
      const dpr = window.devicePixelRatio || 1;
      setViewport({
        width: Math.max(1, Math.floor(rect.width)),
        height: Math.max(1, Math.floor(rect.height)),
        dpr,
      });
    };

    updateSize();
    const observer = new ResizeObserver(updateSize);
    observer.observe(container);
    window.addEventListener("resize", updateSize);

    let dprMedia: MediaQueryList | null = null;
    const subscribeDpr = () => {
      dprMedia?.removeEventListener("change", onDprChange);
      if (typeof window.matchMedia === "function") {
        dprMedia = window.matchMedia(`(resolution: ${window.devicePixelRatio || 1}dppx)`);
        dprMedia.addEventListener("change", onDprChange);
      }
    };
    const onDprChange = () => {
      updateSize();
      subscribeDpr();
    };
    subscribeDpr();

    return () => {
      observer.disconnect();
      window.removeEventListener("resize", updateSize);
      dprMedia?.removeEventListener("change", onDprChange);
    };
  }, []);

  // Non-passive wheel listener so preventDefault() never triggers passive-event console errors
  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;

    const onWheel = (event: WheelEvent) => {
      event.preventDefault();
      const rect = canvas.getBoundingClientRect();
      canvasRectRef.current = rect;
      if (rect.width <= 0 || rect.height <= 0) return;

      const factor = Math.exp(-event.deltaY * 0.0014);
      markZoom();
      if (viewMode === "2d") {
        const nx = (event.clientX - rect.left) / rect.width;
        const ny = (event.clientY - rect.top) / rect.height;
        const aspect = rect.width / rect.height;

        setCam2d((prev) => {
          const nextZoom = clampZoom2D(prev.zoom * factor);
          const before = screenToLatLon2D(nx, ny, aspect, prev);
          const { halfLonDeg, halfLatDeg } = worldHalfSpan2D(aspect, nextZoom);
          const ndcX = nx * 2 - 1;
          const ndcY = 1 - ny * 2;
          return {
            zoom: nextZoom,
            centerLon: wrapLonDeg(before.lon - ndcX * halfLonDeg),
            centerLat: clampLatDeg(before.lat - ndcY * halfLatDeg, 85),
          };
        });
      } else {
        setCam3d((prev) => ({
          ...prev,
          distance: clampDistance3D(prev.distance / factor),
        }));
      }
    };

    canvas.addEventListener("wheel", onWheel, { passive: false });
    return () => canvas.removeEventListener("wheel", onWheel);
  }, [viewMode, markZoom]);

  // Sync elevation texture to GPU
  useEffect(() => {
    const renderer = rendererRef.current;
    if (!renderer || !elevationBuffer || editWidth <= 0 || editHeight <= 0) return;
    renderer.setElevation(elevationBuffer, editWidth, editHeight);
  }, [elevationBuffer, editWidth, editHeight, contextVersion]);

  // Sync active data texture + LUT to GPU (passing memoized lutPreview to avoid double build)
  useEffect(() => {
    const renderer = rendererRef.current;
    if (!renderer || !dataBuffer || dataWidth <= 0 || dataHeight <= 0) return;
    renderer.setDataLayer(dataBuffer, dataWidth, dataHeight, lutPreview);
  }, [dataBuffer, dataWidth, dataHeight, lutPreview, contextVersion]);

  // Sync lake mask texture to GPU
  useEffect(() => {
    const renderer = rendererRef.current;
    if (!renderer) return;
    renderer.setLakeMask(lakeMaskBuffer, editWidth, editHeight);
  }, [lakeMaskBuffer, editWidth, editHeight, contextVersion]);

  // Sync vector overlays to GPU VBOs
  useEffect(() => {
    const renderer = rendererRef.current;
    if (!renderer) return;
    renderer.setRivers(rivers);
  }, [rivers, contextVersion]);

  useEffect(() => {
    const renderer = rendererRef.current;
    if (!renderer) return;
    renderer.setWindField(
      windField?.u ?? null,
      windField?.v ?? null,
      windField?.width ?? 0,
      windField?.height ?? 0,
    );
  }, [windField, contextVersion]);

  useEffect(() => {
    const renderer = rendererRef.current;
    if (!renderer) return;
    renderer.setOceanCurrentField(
      oceanCurrentField?.u ?? null,
      oceanCurrentField?.v ?? null,
      oceanCurrentField?.width ?? 0,
      oceanCurrentField?.height ?? 0,
    );
  }, [oceanCurrentField, contextVersion]);

  const plateBoundaries = plateView?.boundaries ?? null;
  useEffect(() => {
    rendererRef.current?.setPlateBoundaries(plateBoundaries);
  }, [plateBoundaries, contextVersion]);

  // Camera changes and queued brush patches share the same backing size and theme.
  const redraw = useCallback(() => {
    const canvas = canvasRef.current;
    const renderer = rendererRef.current;
    if (!canvas || !renderer || !pixelWidth || !pixelHeight) return;
    // CSS keeps the map and pointer coordinates fixed. The compositor downsamples
    // the larger WebGL backing buffer to the display's physical pixel grid.
    if (canvas.width !== pixelWidth) canvas.width = pixelWidth;
    if (canvas.height !== pixelHeight) canvas.height = pixelHeight;
    renderer.render(viewMode, pixelWidth, pixelHeight, cam2d, cam3d, overlays, theme, {
      supersampling,
      classification,
      interactive,
    });
  }, [
    viewMode, theme, pixelWidth, pixelHeight, supersampling,
    classification, interactive, cam2d, cam3d, overlays,
  ]);

  useEffect(() => {
    redrawRef.current = redraw;
    scheduleRedraw();
  }, [
    scheduleRedraw,
    redraw,
    elevationBuffer,
    dataBuffer,
    lakeMaskBuffer,
    rivers,
    windField,
    oceanCurrentField,
    plateBoundaries,
    lutPreview,
    layer,
    month,
    contextVersion,
  ]);

  useEffect(() => {
    onGraphicsInfo?.(gpuCaps && {
      ...gpuCaps, width: pixelWidth, height: pixelHeight, supersampling, dpr: viewport.dpr,
    });
  }, [onGraphicsInfo, pixelWidth, pixelHeight, supersampling, gpuCaps, viewport.dpr]);

  const sampleAtClientPos = useCallback(
    (clientX: number, clientY: number): HoverSample | null => {
      const canvas = canvasRef.current;
      if (!canvas || !dataView || dataWidth <= 0 || dataHeight <= 0) {
        return null;
      }
      const rect = canvasRectRef.current ?? canvas.getBoundingClientRect();
      if (rect.width <= 0 || rect.height <= 0) {
        return null;
      }
      const nx = (clientX - rect.left) / rect.width;
      const ny = (clientY - rect.top) / rect.height;
      const aspect = rect.width / rect.height;

      let lat: number;
      let lon: number;
      if (viewMode === "2d") {
        const hit = screenToLatLon2D(nx, ny, aspect, cam2d);
        if (!hit.inside) return null;
        lat = hit.lat;
        lon = hit.lon;
      } else {
        const hit = screenToLatLon3D(nx, ny, aspect, cam3d);
        if (!hit.hit) return null;
        lat = hit.lat;
        lon = hit.lon;
      }

      const u = (wrapLonDeg(lon) + 180) / 360;
      const v = Math.max(0, Math.min(0.999999, (90 - lat) / 180));

      const dx = Math.max(0, Math.min(dataWidth - 1, Math.floor(u * dataWidth)));
      const dy = Math.max(0, Math.min(dataHeight - 1, Math.floor(v * dataHeight)));
      const value = dataView[dy * dataWidth + dx] ?? 0;

      let elevationM: number | null = null;
      if (elevView && editWidth > 0 && editHeight > 0) {
        const ex = Math.max(0, Math.min(editWidth - 1, Math.floor(u * editWidth)));
        const ey = Math.max(0, Math.min(editHeight - 1, Math.floor(v * editHeight)));
        elevationM = elevView[ey * editWidth + ex] ?? null;
      }

      return { lat, lon, value, elevationM };
    },
    [cam2d, cam3d, dataHeight, dataView, dataWidth, editHeight, editWidth, elevView, viewMode],
  );

  const brushRadiusDeg = brushRadiusKm / KM_PER_DEG;
  const ringRadiusDeg = placedRadiusKm === null ? brushRadiusDeg : placedRadiusKm / KM_PER_DEG;

  const handlePointerDown = (event: React.PointerEvent<HTMLCanvasElement>) => {
    const canvas = canvasRef.current;
    if (canvas) {
      canvasRectRef.current = canvas.getBoundingClientRect();
    }
    const isAuxPan = event.button === 1 || event.button === 2;
    if (event.button !== 0 && !isAuxPan) return;

    event.currentTarget.setPointerCapture(event.pointerId);
    // A drag that starts beside the globe turns it, whatever the tool.
    const brushStart =
      event.button === 0 && isBrushMode ? sampleAtClientPos(event.clientX, event.clientY) : null;
    const strokeId = brushStart ? nextStrokeIdRef.current++ : 0;
    const flattenAnchorM = brushStart?.elevationM ?? null;
    const drawsLine = event.button === 0 && !spacePanActive && Boolean(plateView?.onDraw);
    const lineStart = drawsLine ? sampleAtClientPos(event.clientX, event.clientY) : null;

    dragRef.current = {
      pointerId: event.pointerId,
      mode: brushStart ? "brush" : lineStart ? "line" : "pan",
      line: lineStart && [lineStart, lineStart],
      strokeId,
      flattenAnchorM,
      lastStamp: brushStart,
      startX: event.clientX,
      startY: event.clientY,
      lastX: event.clientX,
      lastY: event.clientY,
      movedPx: 0,
    };

    if (lineStart) return;
    if (!brushStart) {
      setIsPanning(true);
    } else if (onBrushStamp) {
      startDrag();
      onBrushStamp({
        lat: brushStart.lat,
        lon: brushStart.lon,
        strokeId,
        flattenAnchorM,
      });
    }
  };

  const handlePointerMove = (event: React.PointerEvent<HTMLCanvasElement>) => {
    const canvas = canvasRef.current;
    if (canvas) {
      const rect = canvasRectRef.current ?? canvas.getBoundingClientRect();
      const pointer = { x: event.clientX - rect.left, y: event.clientY - rect.top };
      // What is being drawn shows its own outline.
      const drawing = dragRef.current?.mode === "line";
      const isOnGround = brushRingRef.current?.follow(drawing ? null : pointer) ?? true;
      // The ring stands in for the cursor, but only where there is ground to draw it on.
      const besideGround = drawing || dragRef.current?.mode === "brush" ? "crosshair" : "grab";
      event.currentTarget.style.cursor =
        isOnGround || dragRef.current?.mode === "pan" ? "" : besideGround;

      const drag = dragRef.current;
      if (drag && drag.pointerId === event.pointerId) {
        const dx = event.clientX - drag.lastX;
        const dy = event.clientY - drag.lastY;
        drag.lastX = event.clientX;
        drag.lastY = event.clientY;
        drag.movedPx += Math.hypot(dx, dy);
        if (drag.movedPx > 0) startDrag();

        if (drag.mode === "brush" && onBrushStamp) {
          // Distance on the ground keeps a stroke even, also near the poles and the globe's edge.
          const minStepDeg = Math.max(
            STAMP_STEP * brushRadiusDeg,
            MIN_STAMP_STEP_PX *
              degreesPerPixel(viewMode, viewport.width, viewport.height, cam2d, cam3d),
          );
          // A fast drag skips ground between two pointer events, so look at what lies between.
          const steps = Math.max(1, Math.ceil(Math.hypot(dx, dy) / MIN_STAMP_STEP_PX));
          for (let i = 1; i <= steps; i++) {
            const back = 1 - i / steps;
            const sample = sampleAtClientPos(event.clientX - dx * back, event.clientY - dy * back);
            if (!sample) continue;
            const { lastStamp } = drag;
            if (lastStamp && courseTo(lastStamp, sample).distanceDeg < minStepDeg) continue;
            drag.lastStamp = sample;
            onBrushStamp({
              lat: sample.lat,
              lon: sample.lon,
              strokeId: drag.strokeId,
              flattenAnchorM: drag.flattenAnchorM,
            });
          }
        } else if (drag.mode === "line" && drag.line && drag.movedPx >= CLICK_SLOP_PX) {
          // Beyond the edge of the globe the line stays where it left it.
          const end = sampleAtClientPos(event.clientX, event.clientY);
          if (end) {
            drag.line = [drag.line[0], end];
            plateView?.onDraw?.(...drag.line, "drawing");
          }
        } else if (drag.mode === "pan" && rect.width > 0 && rect.height > 0) {
          const aspect = rect.width / rect.height;
          if (viewMode === "2d") {
            setCam2d((prev) => {
              const { halfLonDeg, halfLatDeg } = worldHalfSpan2D(aspect, prev.zoom);
              const dLon = (-dx / rect.width) * (2 * halfLonDeg);
              const dLat = (dy / rect.height) * (2 * halfLatDeg);
              return {
                ...prev,
                centerLon: wrapLonDeg(prev.centerLon + dLon),
                centerLat: clampLatDeg(prev.centerLat + dLat, 85),
              };
            });
          } else {
            setCam3d((prev) => {
              const sensitivity = 0.0052 * Math.max(0.45, (prev.distance - 0.8) / 1.75);
              return {
                ...prev,
                yaw: prev.yaw - dx * sensitivity,
                pitch: Math.max(-1.45, Math.min(1.45, prev.pitch + dy * sensitivity)),
              };
            });
          }
        }
      }
    }

    onHover(sampleAtClientPos(event.clientX, event.clientY));
  };

  const handlePointerUp = (event: React.PointerEvent<HTMLCanvasElement>) => {
    const drag = dragRef.current;
    if (!drag || drag.pointerId !== event.pointerId) return;
    if (event.currentTarget.hasPointerCapture(event.pointerId)) {
      event.currentTarget.releasePointerCapture(event.pointerId);
    }
    const wasInspectClick =
      event.type === "pointerup" &&
      drag.mode !== "brush" &&
      event.button === 0 &&
      drag.movedPx < CLICK_SLOP_PX;
    dragRef.current = null;
    endDrag();
    setIsPanning(false);

    if (drag.line && !wasInspectClick) {
      plateView?.onDraw?.(...drag.line, event.type === "pointerup" ? "done" : "cancelled");
    }
    if (wasInspectClick) {
      const sample = sampleAtClientPos(event.clientX, event.clientY);
      if (sample && plateView) {
        const degPerPx = degreesPerPixel(viewMode, viewport.width, viewport.height, cam2d, cam3d);
        plateView.onClickMap({ lat: sample.lat, lon: sample.lon }, BOUNDARY_REACH_PX * degPerPx);
      } else if (sample) {
        onSelectPoint(sample.lat, sample.lon);
      }
    }
  };

  // Project pinned inspection marker to normalized viewport coordinates
  const markerScreen = useMemo(() => {
    if (!pinnedPoint || viewport.width <= 0 || viewport.height <= 0) {
      return null;
    }
    const aspect = viewport.width / viewport.height;
    return viewMode === "2d"
      ? latLonToScreen2D(pinnedPoint.lat, pinnedPoint.lon, aspect, cam2d)
      : latLonToScreen3D(pinnedPoint.lat, pinnedPoint.lon, aspect, cam3d);
  }, [pinnedPoint, viewport.width, viewport.height, viewMode, cam2d, cam3d]);

  const cursorClass = isPanning
    ? "cursor-grabbing"
    : spacePanActive
      ? "cursor-grab"
      : showsRing
        ? "cursor-none"
        : "cursor-crosshair";

  const gpuDisplayScale =
    gpuCaps && editWidth > 0 && editHeight > 0
      ? clampTextureDims(editWidth, editHeight, gpuCaps.maxTextureSize)
      : null;

  return (
    <div
      ref={containerRef}
      className="relative h-full w-full overflow-hidden bg-canvas select-none"
    >
      <canvas
        ref={canvasRef}
        data-testid="map-webgl-canvas"
        data-view-mode={viewMode}
        data-rendered-layer={dataBuffer ? (plateView ? "plates" : layer) : ""}
        data-camera-lon={cam2d.centerLon.toFixed(1)}
        data-camera-zoom={cam2d.zoom.toFixed(2)}
        className={`block h-full w-full ${cursorClass}`}
        onContextMenu={(e) => e.preventDefault()}
        onPointerDown={handlePointerDown}
        onPointerMove={handlePointerMove}
        onPointerUp={handlePointerUp}
        onPointerCancel={handlePointerUp}
        onLostPointerCapture={handlePointerUp}
        onPointerLeave={() => {
          brushRingRef.current?.follow(null);
          onHover(null);
        }}
      />

      {gpuDisplayScale?.downscaled && !glError && (
        <div
          role="status"
          data-testid="gpu-downscale-notice"
          className="pointer-events-none absolute top-3 left-1/2 z-20 -translate-x-1/2 rounded-sm border border-brass-line bg-panel/92 px-2.5 py-1 text-[11px] text-brass shadow-atlas backdrop-blur"
        >
          GPU preview clamped to {gpuDisplayScale.texWidth}×{gpuDisplayScale.texHeight} (GPU
          MAX_TEXTURE_SIZE={gpuCaps?.maxTextureSize}) — simulation & exports stay full{" "}
          {editWidth}×{editHeight}
        </div>
      )}

      {glError && (
        <div
          role="alert"
          className="absolute inset-4 flex items-center justify-center rounded-md border border-danger-line bg-danger-soft/95 p-6 text-sm text-danger"
        >
          WebGL2 initialization failed: {glError}
        </div>
      )}

      {showsRing && (
        <BrushRing
          ref={brushRingRef}
          radiusDeg={ringRadiusDeg}
          viewMode={viewMode}
          widthPx={viewport.width}
          heightPx={viewport.height}
          cam2d={cam2d}
          cam3d={cam3d}
        />
      )}

      {markerScreen?.visible && (
        <div
          data-testid="pinned-marker"
          className="pointer-events-none absolute -translate-x-1/2 -translate-y-1/2"
          style={{
            left: `${markerScreen.nx * 100}%`,
            top: `${markerScreen.ny * 100}%`,
          }}
        >
          <div className="h-3.5 w-3.5 rounded-full border-2 border-pin-ring bg-brass shadow-[0_0_8px_rgba(0,0,0,0.75)]" />
        </div>
      )}

      {plateView && (
        <PlateHandles
          plates={plateView.plates}
          selected={plateView.selected}
          cutLine={plateView.cutLine}
          stroke={plateView.stroke}
          pressThrough={plateView.pressThrough}
          onSelect={plateView.onSelect}
          onMove={plateView.onMove}
          onSetMotion={plateView.onSetMotion}
          viewMode={viewMode}
          widthPx={viewport.width}
          heightPx={viewport.height}
          cam2d={cam2d}
          cam3d={cam3d}
        />
      )}

      <MapHudOverlay
        legend={plateView?.legend}
        layerLabel={spec.label}
        viewMode={viewMode}
        zoom2d={cam2d.zoom}
        lutPreview={lutPreview}
        legendMinLabel={legendLabels.minLabel}
        legendMaxLabel={legendLabels.maxLabel}
        classKey={classKey}
        hudInsetLeftPx={hudInsetLeftPx}
        hudInsetRightPx={hudInsetRightPx}
        hudTransitionDisabled={hudTransitionDisabled}
        layerPopoverOpen={layerPopoverOpen}
        layerPopoverContent={layerPopoverContent}
        onToggleLayerPopover={onToggleLayerPopover}
        onCloseLayerPopover={onCloseLayerPopover}
        bottomCenterSlot={bottomCenterSlot}
        onZoomIn={handleZoomIn}
        onZoomOut={handleZoomOut}
        onResetCamera={resetCamera}
      />
    </div>
  );
});
