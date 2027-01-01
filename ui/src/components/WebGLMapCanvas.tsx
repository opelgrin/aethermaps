import { memo, useCallback, useEffect, useImperativeHandle, useMemo, useRef, useState } from "react";

import type {
  DirtyPatch,
  GeoCropBounds,
  LayerId,
  PlateInfo,
  PoliticalMap,
  RegionFrame,
  RiverNetwork,
  ViewportBookmark,
} from "../bridge";
import { LAYER_SPECS, rasterAsFloat32 } from "../bridge";
import type { ActiveTool } from "../lib/hotkeys";
import { CLICK_SLOP_PX, wheelZoomFactor, ZOOM_STEP } from "../lib/mapGestures";
import { mapResolution, type RenderPreferences } from "../lib/renderQuality";
import { useCanvasSize, useGlRenderer, useRedrawFrame } from "../hooks/useMapCanvas";
import { useMapInteraction } from "../hooks/useMapInteraction";
import type { RealmsCanvasView } from "../hooks/useRealmsMode";
import type { ResolvedTheme } from "../lib/theme";
import {
  cellIndexAt,
  clampDistance3D,
  clampLatDeg,
  clampZoom2D,
  degreesPerPixel,
  distanceFromZoom2D,
  latLonToScreen2D,
  latLonToScreen3D,
  screenToLatLon2D,
  worldHalfSpan2D,
  wrapLonDeg,
  zoomFromDistance3D,
} from "../webgl/camera";
import { courseTo, KM_PER_DEG, type LatLon } from "../lib/globe";
import type { DrawPhase } from "../lib/plates";
import { defaultFrame } from "../lib/regions";
import { presentClassIds } from "../lib/climateClasses";
import { useUnitSystem } from "../hooks/useUnitSystem";
import type { LayerShaderParams } from "../webgl/luts";
import { buildLayerLut, getLayerLegendLabels } from "../webgl/luts";
import { MapRenderer } from "../webgl/MapRenderer";
import type { GpuCapabilities } from "../webgl/SurfaceTextures";
import { clampTextureDims } from "../webgl/textureScale";
import { frameCameraZoom } from "../webgl/regionCamera";
import { namedPlaces } from "../webgl/mapLabels";
import { fromScreen, type MapView, type ScreenPoint } from "../webgl/mapView";
import { worldNamesView } from "../webgl/namesView";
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
import { MapPin } from "./MapPin";
import { PoliticalNames, type PoliticalNamesHandle } from "./PoliticalNames";
import { PlateMotionArrows } from "./plates/PlateArrow";
import { PlateHandles, type PlateHandlesProps } from "./plates/PlateHandles";
import { frameCursor, startFrameDrag, type FrameDrag } from "./regions/frameDrag";
import { RegionFrames, type RegionCanvasView } from "./regions/RegionFrames";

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

/** Where the map looks, and how closely. */
type MapPlace = Pick<ViewportBookmark, "center_lat_deg" | "center_lon_deg" | "zoom">;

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
  jumpToBookmark: (bm: MapPlace) => void;
  /** Brings a frame on the ground into view. */
  showFrame: (frame: RegionFrame) => void;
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
  politicalMap: PoliticalMap | null;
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
  /** Read-only tectonic plates layer and/or boundary lines over the normal map. */
  plateOverlay?: {
    lut: LayerShaderParams | null;
    boundaries: Float32Array | null;
    plates: readonly PlateInfo[] | null;
    showBoundaryKey?: boolean;
  } | null;
  /** Set while the user picks the place of a regional map. */
  regionView?: RegionCanvasView | null;
  /** Set while the user looks at the parts of the political map. */
  realmsView?: RealmsCanvasView | null;
  onHover: (sample: HoverSample | null) => void;
  onSelectPoint: (lat: number, lon: number) => void;
  onBrushStamp?: (stamp: BrushStampEvent) => void;
}

interface DragState {
  pointerId: number;
  mode: "pan" | "brush" | "line" | "frame";
  frame: FrameDrag | null;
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

/** Distance between the stamps of a stroke, as a share of the brush radius. */
const STAMP_STEP = 0.22;
const MIN_STAMP_STEP_PX = 4;
const NO_PROVINCES: readonly number[] = [];
const DEG_TO_RAD = Math.PI / 180;
const RAD_TO_DEG = 180 / Math.PI;
/** Distance from a plate boundary at which a click still selects it. */
const BOUNDARY_REACH_PX = 9;

function pointerIn(event: { clientX: number; clientY: number }, rect: DOMRect): ScreenPoint {
  return { x: event.clientX - rect.left, y: event.clientY - rect.top };
}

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
  politicalMap,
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
  plateOverlay = null,
  regionView = null,
  realmsView = null,
  onHover,
  onSelectPoint,
  onBrushStamp,
}: WebGLMapCanvasProps) {
  const containerRef = useRef<HTMLDivElement | null>(null);
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const brushRingRef = useRef<BrushRingHandle | null>(null);
  const namesRef = useRef<PoliticalNamesHandle | null>(null);
  const dragRef = useRef<DragState | null>(null);
  const nextStrokeIdRef = useRef<number>(1);
  const { scheduleRedraw, redrawRef } = useRedrawFrame();

  const [cam2d, setCam2d] = useState<Camera2D>(DEFAULT_CAMERA_2D);
  const [cam3d, setCam3d] = useState<Camera3D>(DEFAULT_CAMERA_3D);
  const { rendererRef, glError, gpuCaps, contextVersion } = useGlRenderer(canvasRef, MapRenderer);
  const { viewport, canvasRectRef } = useCanvasSize(containerRef, canvasRef);
  const [isPanning, setIsPanning] = useState(false);

  const isBrushMode = activeTool !== "inspect" && !spacePanActive;
  const placedRadiusKm = spacePanActive ? null : (plateView?.pointerRadiusKm ?? null);
  const showsRing = isBrushMode || placedRadiusKm !== null;
  const unitSystem = useUnitSystem();
  const spec = LAYER_SPECS[layer];
  const layerLut = useMemo(() => buildLayerLut(layer, month !== null), [layer, month]);
  const plateLut = plateView?.lut ?? plateOverlay?.lut ?? null;
  const lutPreview = plateLut ?? layerLut;
  const dtype = plateLut ? "u8" : spec.dtype;
  const isReadOnlyPlates = !plateView && Boolean(plateOverlay?.lut);
  const legendLabels = useMemo(
    () =>
      isReadOnlyPlates
        ? { minLabel: "Tectonic Plates", maxLabel: "Categorical" }
        : getLayerLegendLabels(layer, month !== null, unitSystem),
    [isReadOnlyPlates, layer, month, unitSystem],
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
      !plateLut && (layer === "biome" || layer === "koppen") && dataView instanceof Uint8Array
        ? { layer, presentIds: presentClassIds(dataView) }
        : null,
    [plateLut, layer, dataView],
  );

  const politicalKey = useMemo(
    () =>
      !plateView &&
      politicalMap &&
      (overlays.cities || overlays.routes)
        ? {
            showCities: overlays.cities,
            showRoutes: overlays.routes,
            hasFloodedCities: politicalMap.cities.some((city) => city.is_flooded),
          }
        : null,
    [plateView, politicalMap, overlays.cities, overlays.routes],
  );

  const { active, zoom: markZoom, startDrag, endDrag } = useMapInteraction();
  const renderingActive = active || timelinePlaying;
  const { width: pixelWidth, height: pixelHeight, supersampling } = gpuCaps
    ? mapResolution(viewport, gpuCaps, rendering, renderingActive)
    : { width: 0, height: 0, supersampling: 1 };
  // Edges of plates and realms follow the smooth lines drawn along them, whatever the preference
  // for data layers.
  const classification =
    plateView || layer === "realms" ? "cartographic" : rendering.classification;
  const interactive =
    rendering.adaptive && renderingActive && classification === "cartographic";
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

  const handleZoomIn = useCallback(() => zoomStep(ZOOM_STEP), [zoomStep]);
  const handleZoomOut = useCallback(() => zoomStep(1 / ZOOM_STEP), [zoomStep]);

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
    [rendererRef, editHeight, editWidth, elevView, scheduleRedraw],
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

  const jumpToBookmark = useCallback((bm: MapPlace) => {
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

  const showFrame = useCallback(
    (frame: RegionFrame) => {
      const zoom = clampZoom2D(frameCameraZoom(frame, viewport.width / viewport.height));
      const center = { center_lat_deg: frame.center_lat_deg, center_lon_deg: frame.center_lon_deg };
      jumpToBookmark({ ...center, zoom });
    },
    [jumpToBookmark, viewport.height, viewport.width],
  );

  useImperativeHandle(
    ref,
    () => ({
      zoomIn: handleZoomIn,
      zoomOut: handleZoomOut,
      resetCamera,
      applyElevationPatch,
      captureCameraSnapshot,
      jumpToBookmark,
      showFrame,
    }),
    [
      applyElevationPatch,
      captureCameraSnapshot,
      handleZoomIn,
      handleZoomOut,
      jumpToBookmark,
      resetCamera,
      showFrame,
    ],
  );

  // Non-passive wheel listener so preventDefault() never triggers passive-event console errors
  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;

    const onWheel = (event: WheelEvent) => {
      event.preventDefault();
      const rect = canvas.getBoundingClientRect();
      canvasRectRef.current = rect;
      if (rect.width <= 0 || rect.height <= 0) return;

      const factor = wheelZoomFactor(event.deltaY);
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
  }, [canvasRectRef, viewMode, markZoom]);

  // Sync elevation texture to GPU
  useEffect(() => {
    const renderer = rendererRef.current;
    if (!renderer || !elevationBuffer || editWidth <= 0 || editHeight <= 0) return;
    renderer.setElevation(elevationBuffer, editWidth, editHeight);
  }, [rendererRef, elevationBuffer, editWidth, editHeight, contextVersion]);

  // Sync active data texture + LUT to GPU (passing memoized lutPreview to avoid double build)
  useEffect(() => {
    const renderer = rendererRef.current;
    if (!renderer || !dataBuffer || dataWidth <= 0 || dataHeight <= 0) return;
    renderer.setDataLayer(dataBuffer, dataWidth, dataHeight, lutPreview);
  }, [rendererRef, dataBuffer, dataWidth, dataHeight, lutPreview, contextVersion]);

  // Sync lake mask texture to GPU
  useEffect(() => {
    const renderer = rendererRef.current;
    if (!renderer) return;
    renderer.setLakeMask(lakeMaskBuffer, editWidth, editHeight);
  }, [rendererRef, lakeMaskBuffer, editWidth, editHeight, contextVersion]);

  // Sync vector overlays to GPU VBOs
  useEffect(() => {
    const renderer = rendererRef.current;
    if (!renderer) return;
    renderer.setRivers(rivers);
  }, [rendererRef, rivers, contextVersion]);

  useEffect(() => {
    const renderer = rendererRef.current;
    if (!renderer) return;
    renderer.setWindField(
      windField?.u ?? null,
      windField?.v ?? null,
      windField?.width ?? 0,
      windField?.height ?? 0,
    );
  }, [rendererRef, windField, contextVersion]);

  useEffect(() => {
    const renderer = rendererRef.current;
    if (!renderer) return;
    renderer.setOceanCurrentField(
      oceanCurrentField?.u ?? null,
      oceanCurrentField?.v ?? null,
      oceanCurrentField?.width ?? 0,
      oceanCurrentField?.height ?? 0,
    );
  }, [rendererRef, oceanCurrentField, contextVersion]);

  useEffect(() => {
    rendererRef.current?.setPoliticalMap(politicalMap);
  }, [rendererRef, politicalMap, contextVersion]);

  const selectedProvinces = realmsView?.selectedProvinces ?? NO_PROVINCES;
  useEffect(() => {
    rendererRef.current?.setSelectedProvinces(politicalMap, selectedProvinces);
  }, [rendererRef, politicalMap, selectedProvinces, contextVersion]);

  const plateBoundaries = plateView?.boundaries ?? plateOverlay?.boundaries ?? null;
  useEffect(() => {
    rendererRef.current?.setPlateBoundaries(plateBoundaries);
  }, [rendererRef, plateBoundaries, contextVersion]);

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
      pixelRatio: pixelHeight / supersampling / viewport.height,
    });
  }, [
    rendererRef,
    viewMode, theme, pixelWidth, pixelHeight, supersampling, viewport.height,
    classification, interactive, cam2d, cam3d, overlays,
  ]);

  useEffect(() => {
    redrawRef.current = redraw;
    scheduleRedraw();
  }, [
    redrawRef,
    scheduleRedraw,
    redraw,
    elevationBuffer,
    dataBuffer,
    lakeMaskBuffer,
    rivers,
    windField,
    oceanCurrentField,
    politicalMap,
    selectedProvinces,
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
      const view = { viewMode, widthPx: rect.width, heightPx: rect.height, cam2d, cam3d };
      const point = fromScreen(view, pointerIn({ clientX, clientY }, rect));
      if (!point) return null;
      const value = dataView[cellIndexAt(dataWidth, dataHeight, point)] ?? 0;
      const elevationM =
        elevView && editWidth > 0 && editHeight > 0
          ? (elevView[cellIndexAt(editWidth, editHeight, point)] ?? null)
          : null;
      return { ...point, value, elevationM };
    },
    [canvasRectRef, cam2d, cam3d, dataHeight, dataView, dataWidth, editHeight, editWidth, elevView, viewMode],
  );

  const mapView = useMemo<MapView>(
    () => ({ viewMode, widthPx: viewport.width, heightPx: viewport.height, cam2d, cam3d }),
    [viewMode, viewport.width, viewport.height, cam2d, cam3d],
  );
  const namesView = useMemo(() => worldNamesView(mapView), [mapView]);
  const places = useMemo(() => politicalMap && namedPlaces(politicalMap), [politicalMap]);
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
    const frameDrag =
      event.button === 0 && !spacePanActive && regionView?.onChange && canvasRectRef.current
        ? startFrameDrag(mapView, regionView.frame, pointerIn(event, canvasRectRef.current))
        : null;

    dragRef.current = {
      pointerId: event.pointerId,
      mode: brushStart ? "brush" : lineStart ? "line" : frameDrag ? "frame" : "pan",
      frame: frameDrag,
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

    if (lineStart || frameDrag) return;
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

  /** Places the brush ring and picks the cursor that goes with it. */
  const followPointer = (event: React.PointerEvent<HTMLCanvasElement>, rect: DOMRect) => {
    const pointer = pointerIn(event, rect);
    const mode = dragRef.current?.mode;
    if (regionView && !spacePanActive) {
      // While something is dragged, its cursor stays.
      if (mode === "pan") event.currentTarget.style.cursor = "";
      else if (mode !== "frame") {
        event.currentTarget.style.cursor = regionView.onChange
          ? frameCursor(mapView, regionView.frame, pointer)
          : "grab";
      }
      return;
    }
    // What is being drawn shows its own outline.
    const isOnGround = brushRingRef.current?.follow(mode === "line" ? null : pointer) ?? true;
    // The ring stands in for the cursor, but only where there is ground to draw it on.
    const besideGround = mode === "line" || mode === "brush" ? "crosshair" : "grab";
    event.currentTarget.style.cursor = isOnGround || mode === "pan" ? "" : besideGround;
  };

  /** Stamps the brush along the last `dx` and `dy` pixels of a stroke. */
  const stampAlong = (
    drag: DragState,
    event: React.PointerEvent<HTMLCanvasElement>,
    dx: number,
    dy: number,
  ) => {
    if (!onBrushStamp) return;
    // Distance on the ground keeps a stroke even, also near the poles and the globe's edge.
    const minStepDeg = Math.max(
      STAMP_STEP * brushRadiusDeg,
      MIN_STAMP_STEP_PX * degreesPerPixel(viewMode, viewport.width, viewport.height, cam2d, cam3d),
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
  };

  const extendLine = (drag: DragState, event: React.PointerEvent<HTMLCanvasElement>) => {
    if (!drag.line || drag.movedPx < CLICK_SLOP_PX) return;
    // Beyond the edge of the globe the line stays where it left it.
    const end = sampleAtClientPos(event.clientX, event.clientY);
    if (!end) return;
    drag.line = [drag.line[0], end];
    plateView?.onDraw?.(...drag.line, "drawing");
  };

  const dragFrame = (drag: DragState, event: React.PointerEvent<HTMLCanvasElement>) => {
    if (drag.movedPx < CLICK_SLOP_PX) return;
    const to = sampleAtClientPos(event.clientX, event.clientY);
    if (to && drag.frame) regionView?.onChange?.(drag.frame.follow(to));
  };

  const panBy = (rect: DOMRect, dx: number, dy: number) => {
    if (rect.width <= 0 || rect.height <= 0) return;
    if (viewMode === "2d") {
      const aspect = rect.width / rect.height;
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
  };

  const continueDrag = (event: React.PointerEvent<HTMLCanvasElement>, rect: DOMRect) => {
    const drag = dragRef.current;
    if (!drag || drag.pointerId !== event.pointerId) return;
    const dx = event.clientX - drag.lastX;
    const dy = event.clientY - drag.lastY;
    drag.lastX = event.clientX;
    drag.lastY = event.clientY;
    drag.movedPx += Math.hypot(dx, dy);
    if (drag.movedPx > 0) startDrag();

    if (drag.mode === "brush") stampAlong(drag, event, dx, dy);
    else if (drag.mode === "line") extendLine(drag, event);
    else if (drag.mode === "frame") dragFrame(drag, event);
    else panBy(rect, dx, dy);
  };

  const handlePointerMove = (event: React.PointerEvent<HTMLCanvasElement>) => {
    const rect = canvasRectRef.current ?? canvasRef.current?.getBoundingClientRect();
    if (rect) {
      followPointer(event, rect);
      continueDrag(event, rect);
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
    if (drag.frame && event.type !== "pointerup") regionView?.onChange?.(drag.frame.before);
    if (wasInspectClick) {
      const sample = sampleAtClientPos(event.clientX, event.clientY);
      if (sample && plateView) {
        const degPerPx = degreesPerPixel(viewMode, viewport.width, viewport.height, cam2d, cam3d);
        plateView.onClickMap({ lat: sample.lat, lon: sample.lon }, BOUNDARY_REACH_PX * degPerPx);
      } else if (sample && regionView) {
        if (!regionView.frame) regionView.onChange?.(defaultFrame(sample));
      } else if (sample && realmsView && canvasRectRef.current) {
        const place = namesRef.current?.placeAt(pointerIn(event, canvasRectRef.current));
        const city = typeof place === "number" ? place : null;
        const isLand = sample.elevationM === null || sample.elevationM >= 0;
        realmsView.onClickMap({ lat: sample.lat, lon: sample.lon, isLand }, city);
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

  const selectedCity = realmsView?.selectedCity ?? null;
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

      {places &&
        (overlays.cities || overlays.labels || selectedCity !== null) &&
        viewport.width > 0 && !glError && (
        <PoliticalNames
          ref={namesRef}
          places={places}
          view={namesView}
          pixelRatio={viewport.dpr}
          showCities={overlays.cities}
          showLabels={overlays.labels}
          selected={selectedCity}
        />
      )}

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

      {regionView && <RegionFrames view={mapView} regions={regionView} />}

      {markerScreen?.visible && (
        <MapPin
          testId="pinned-marker"
          left={`${markerScreen.nx * 100}%`}
          top={`${markerScreen.ny * 100}%`}
          variant={realmsView ? "crosshair" : "dot"}
        />
      )}

      {!plateView && plateOverlay?.plates && (
        <PlateMotionArrows
          plates={plateOverlay.plates}
          viewMode={viewMode}
          widthPx={viewport.width}
          heightPx={viewport.height}
          cam2d={cam2d}
          cam3d={cam3d}
        />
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
        layerLabel={isReadOnlyPlates ? "Plates" : spec.label}
        viewMode={viewMode}
        zoom2d={cam2d.zoom}
        lutPreview={lutPreview}
        legendMinLabel={legendLabels.minLabel}
        legendMaxLabel={legendLabels.maxLabel}
        classKey={classKey}
        politicalKey={politicalKey}
        showBoundaryKey={!plateView && Boolean(plateOverlay?.showBoundaryKey)}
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
