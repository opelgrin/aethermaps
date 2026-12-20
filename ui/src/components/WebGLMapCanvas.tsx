import { useCallback, useEffect, useImperativeHandle, useMemo, useRef, useState } from "react";
import { Maximize2, Minus, Plus } from "lucide-react";

import type {
  DirtyPatch,
  GeoCropBounds,
  LayerId,
  RiverNetwork,
  ViewportBookmark,
} from "../bridge";
import { LAYER_SPECS } from "../bridge";
import type { ActiveTool } from "../lib/hotkeys";
import {
  clampLatDeg,
  latLonToScreen2D,
  latLonToScreen3D,
  screenToLatLon2D,
  screenToLatLon3D,
  worldHalfSpan2D,
  wrapLonDeg,
} from "../webgl/camera";
import { buildLayerLut } from "../webgl/luts";
import { MapRenderer } from "../webgl/MapRenderer";
import { DEFAULT_CAMERA_2D, DEFAULT_CAMERA_3D } from "../webgl/types";
import type { Camera2D, Camera3D, OverlayOptions, ViewMode } from "../webgl/types";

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

export interface WebGLMapCanvasHandle {
  zoomIn: () => void;
  zoomOut: () => void;
  resetCamera: () => void;
  applyElevationPatch: (patch: DirtyPatch) => void;
  captureCameraSnapshot: () => ViewportCameraSnapshot;
  jumpToBookmark: (bm: ViewportBookmark) => void;
}

interface VectorFieldData {
  u: ArrayBuffer;
  v: ArrayBuffer;
  width: number;
  height: number;
}

interface WebGLMapCanvasProps {
  ref?: React.Ref<WebGLMapCanvasHandle>;
  viewMode: ViewMode;
  activeTool: ActiveTool;
  brushRadiusKm: number;
  spacePanActive: boolean;
  layer: LayerId;
  month: number | null;
  editWidth: number;
  editHeight: number;
  dataWidth: number;
  dataHeight: number;
  elevationBuffer: ArrayBuffer | null;
  dataBuffer: ArrayBuffer | null;
  lakeMaskBuffer: ArrayBuffer | null;
  rivers: RiverNetwork | null;
  windField: VectorFieldData | null;
  oceanCurrentField: VectorFieldData | null;
  overlays: OverlayOptions;
  pinnedPoint: { lat: number; lon: number } | null;
  /** Optional left/right pixel insets so floating HUD controls never overlap floating panels. */
  hudInsetLeftPx?: number;
  hudInsetRightPx?: number;
  hudTransitionDisabled?: boolean;
  /** Optional bottom-center slot (e.g. TimelineBar) laid out cleanly between Legend and Zoom HUD. */
  bottomCenterSlot?: React.ReactNode;
  onHover: (sample: HoverSample | null) => void;
  onSelectPoint: (lat: number, lon: number) => void;
  onBrushStamp?: (stamp: BrushStampEvent) => void;
  onZoomChange?: (label: string) => void;
}

interface DragState {
  pointerId: number;
  mode: "pan" | "brush";
  strokeId: number;
  flattenAnchorM: number | null;
  lastStampX: number;
  lastStampY: number;
  startX: number;
  startY: number;
  lastX: number;
  lastY: number;
  movedPx: number;
}

const KM_PER_DEG_LAT = 111.195;

export function WebGLMapCanvas({
  ref,
  viewMode,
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
  bottomCenterSlot,
  onHover,
  onSelectPoint,
  onBrushStamp,
  onZoomChange,
}: WebGLMapCanvasProps) {
  const containerRef = useRef<HTMLDivElement | null>(null);
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const rendererRef = useRef<MapRenderer | null>(null);
  const dragRef = useRef<DragState | null>(null);
  const nextStrokeIdRef = useRef<number>(1);

  const [viewport, setViewport] = useState<{ width: number; height: number; dpr: number }>({
    width: 0,
    height: 0,
    dpr: 1,
  });
  const [cam2d, setCam2d] = useState<Camera2D>(DEFAULT_CAMERA_2D);
  const [cam3d, setCam3d] = useState<Camera3D>(DEFAULT_CAMERA_3D);
  const [glError, setGlError] = useState<string | null>(null);
  const [isPanning, setIsPanning] = useState(false);
  const [cursorLocal, setCursorLocal] = useState<{ x: number; y: number } | null>(null);

  const isBrushMode = viewMode === "2d" && activeTool !== "inspect" && !spacePanActive;
  const spec = LAYER_SPECS[layer];
  const lutPreview = useMemo(() => buildLayerLut(layer, month !== null), [layer, month]);

  const zoomStep = useCallback(
    (multiplier: number) => {
      if (viewMode === "2d") {
        setCam2d((prev) => ({
          ...prev,
          zoom: Math.max(0.85, Math.min(16, prev.zoom * multiplier)),
        }));
      } else {
        setCam3d((prev) => ({
          ...prev,
          distance: Math.max(1.32, Math.min(4.8, prev.distance / multiplier)),
        }));
      }
    },
    [viewMode],
  );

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
      const canvas = canvasRef.current;
      if (!renderer || !canvas) return;
      const { x, y, width, height } = patch.rect;

      // Patch CPU elevation buffer in-place so hover readouts & Flatten anchor stay live
      if (elevationBuffer && editWidth > 0 && editHeight > 0) {
        const dst = new Float32Array(elevationBuffer);
        for (let dy = 0; dy < height; dy++) {
          const dstRow = (y + dy) * editWidth + x;
          const srcRow = dy * width;
          dst.set(patch.elevation.subarray(srcRow, srcRow + width), dstRow);
        }
      }

      // Fast partial GPU texture upload via texSubImage2D + immediate frame redraw
      renderer.updateElevationRect(x, y, width, height, patch.elevation);
      const pixelW = Math.max(1, Math.floor(viewport.width * viewport.dpr));
      const pixelH = Math.max(1, Math.floor(viewport.height * viewport.dpr));
      renderer.render(viewMode, pixelW, pixelH, cam2d, cam3d, overlays);
    },
    [
      cam2d,
      cam3d,
      editHeight,
      editWidth,
      elevationBuffer,
      overlays,
      viewMode,
      viewport.dpr,
      viewport.height,
      viewport.width,
    ],
  );

  const captureCameraSnapshot = useCallback((): ViewportCameraSnapshot => {
    const aspect = viewport.height > 0 ? viewport.width / viewport.height : 2.0;
    const { halfLonDeg, halfLatDeg } = worldHalfSpan2D(aspect, cam2d.zoom);
    const latMin = Math.max(-90, cam2d.centerLat - halfLatDeg);
    const latMax = Math.min(90, cam2d.centerLat + halfLatDeg);
    let lonMin = -180;
    let lonMax = 180;
    if (halfLonDeg < 179.5) {
      lonMin = wrapLonDeg(cam2d.centerLon - halfLonDeg);
      lonMax = wrapLonDeg(cam2d.centerLon + halfLonDeg);
    }
    return {
      centerLatDeg: cam2d.centerLat,
      centerLonDeg: cam2d.centerLon,
      zoom: cam2d.zoom,
      cropBounds: {
        lat_min_deg: Number(latMin.toFixed(2)),
        lat_max_deg: Number(latMax.toFixed(2)),
        lon_min_deg: Number(lonMin.toFixed(2)),
        lon_max_deg: Number(lonMax.toFixed(2)),
      },
    };
  }, [cam2d.centerLat, cam2d.centerLon, cam2d.zoom, viewport.height, viewport.width]);

  const jumpToBookmark = useCallback((bm: ViewportBookmark) => {
    setCam2d({
      centerLat: clampLatDeg(bm.center_lat_deg, 85),
      centerLon: wrapLonDeg(bm.center_lon_deg),
      zoom: Math.max(0.85, Math.min(16, bm.zoom)),
    });
  }, []);

  useImperativeHandle(
    ref,
    () => ({
      zoomIn: () => zoomStep(1.45),
      zoomOut: () => zoomStep(1 / 1.45),
      resetCamera,
      applyElevationPatch,
      captureCameraSnapshot,
      jumpToBookmark,
    }),
    [applyElevationPatch, captureCameraSnapshot, jumpToBookmark, resetCamera, zoomStep],
  );

  useEffect(() => {
    if (!onZoomChange) return;
    onZoomChange(
      viewMode === "2d"
        ? `${cam2d.zoom.toFixed(1)}× · ${cam2d.centerLon.toFixed(0)}°E`
        : "3D Orbit",
    );
  }, [cam2d.centerLon, cam2d.zoom, onZoomChange, viewMode]);

  // Initialize single WebGL2 renderer instance on mount
  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    try {
      const renderer = new MapRenderer(canvas);
      rendererRef.current = renderer;
      return () => {
        renderer.dispose();
        rendererRef.current = null;
      };
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      queueMicrotask(() => setGlError(msg));
      return undefined;
    }
  }, []);

  // Track container dimensions cleanly for crisp HiDPI rendering
  useEffect(() => {
    const container = containerRef.current;
    if (!container) return;

    const updateSize = () => {
      const rect = container.getBoundingClientRect();
      const dpr = Math.min(window.devicePixelRatio || 1, 2);
      setViewport({
        width: Math.max(1, Math.floor(rect.width)),
        height: Math.max(1, Math.floor(rect.height)),
        dpr,
      });
    };

    updateSize();
    const observer = new ResizeObserver(updateSize);
    observer.observe(container);
    return () => observer.disconnect();
  }, []);

  // Sync elevation texture to GPU
  useEffect(() => {
    const renderer = rendererRef.current;
    if (!renderer || !elevationBuffer || editWidth <= 0 || editHeight <= 0) return;
    renderer.setElevation(elevationBuffer, editWidth, editHeight);
  }, [elevationBuffer, editWidth, editHeight]);

  // Sync active data texture + LUT to GPU
  useEffect(() => {
    const renderer = rendererRef.current;
    if (!renderer || !dataBuffer || dataWidth <= 0 || dataHeight <= 0) return;
    renderer.setDataLayer(layer, dataBuffer, dataWidth, dataHeight, month !== null);
  }, [layer, dataBuffer, dataWidth, dataHeight, month]);

  // Sync lake mask texture to GPU
  useEffect(() => {
    const renderer = rendererRef.current;
    if (!renderer) return;
    renderer.setLakeMask(lakeMaskBuffer, editWidth, editHeight);
  }, [lakeMaskBuffer, editWidth, editHeight]);

  // Sync vector overlays to GPU VBOs
  useEffect(() => {
    const renderer = rendererRef.current;
    if (!renderer) return;
    renderer.setRivers(rivers);
  }, [rivers]);

  useEffect(() => {
    const renderer = rendererRef.current;
    if (!renderer) return;
    renderer.setWindField(
      windField?.u ?? null,
      windField?.v ?? null,
      windField?.width ?? 0,
      windField?.height ?? 0,
    );
  }, [windField]);

  useEffect(() => {
    const renderer = rendererRef.current;
    if (!renderer) return;
    renderer.setOceanCurrentField(
      oceanCurrentField?.u ?? null,
      oceanCurrentField?.v ?? null,
      oceanCurrentField?.width ?? 0,
      oceanCurrentField?.height ?? 0,
    );
  }, [oceanCurrentField]);

  // Render whenever camera, view mode, overlays, textures, or viewport size changes
  useEffect(() => {
    const canvas = canvasRef.current;
    const renderer = rendererRef.current;
    if (!canvas || !renderer || viewport.width <= 0 || viewport.height <= 0) return;

    const pixelW = Math.max(1, Math.floor(viewport.width * viewport.dpr));
    const pixelH = Math.max(1, Math.floor(viewport.height * viewport.dpr));
    if (canvas.width !== pixelW || canvas.height !== pixelH) {
      canvas.width = pixelW;
      canvas.height = pixelH;
    }

    renderer.render(viewMode, pixelW, pixelH, cam2d, cam3d, overlays);
  }, [
    viewMode,
    viewport,
    cam2d,
    cam3d,
    overlays,
    elevationBuffer,
    dataBuffer,
    lakeMaskBuffer,
    rivers,
    windField,
    oceanCurrentField,
    layer,
    month,
  ]);

  const sampleAtClientPos = useCallback(
    (clientX: number, clientY: number): HoverSample | null => {
      const canvas = canvasRef.current;
      if (!canvas || !dataBuffer || dataWidth <= 0 || dataHeight <= 0) {
        return null;
      }
      const rect = canvas.getBoundingClientRect();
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
      const dIdx = dy * dataWidth + dx;

      let value = 0;
      if (spec.dtype === "u8") {
        value = new Uint8Array(dataBuffer)[dIdx] ?? 0;
      } else {
        value = new Float32Array(dataBuffer)[dIdx] ?? 0;
      }

      let elevationM: number | null = null;
      if (elevationBuffer && editWidth > 0 && editHeight > 0) {
        const ex = Math.max(0, Math.min(editWidth - 1, Math.floor(u * editWidth)));
        const ey = Math.max(0, Math.min(editHeight - 1, Math.floor(v * editHeight)));
        elevationM = new Float32Array(elevationBuffer)[ey * editWidth + ex] ?? null;
      }

      return { lat, lon, value, elevationM };
    },
    [
      cam2d,
      cam3d,
      dataBuffer,
      dataHeight,
      dataWidth,
      editHeight,
      editWidth,
      elevationBuffer,
      spec.dtype,
      viewMode,
    ],
  );

  const handlePointerDown = (event: React.PointerEvent<HTMLCanvasElement>) => {
    // Allow middle-button (1) or right-button (2) to always pan even while a brush is selected
    const isAuxPan = event.button === 1 || event.button === 2;
    if (event.button !== 0 && !isAuxPan) return;

    event.currentTarget.setPointerCapture(event.pointerId);
    const shouldBrush = event.button === 0 && isBrushMode;
    const strokeId = shouldBrush ? nextStrokeIdRef.current++ : 0;
    const sample = shouldBrush ? sampleAtClientPos(event.clientX, event.clientY) : null;
    const flattenAnchorM = sample?.elevationM ?? null;

    dragRef.current = {
      pointerId: event.pointerId,
      mode: shouldBrush ? "brush" : "pan",
      strokeId,
      flattenAnchorM,
      lastStampX: event.clientX,
      lastStampY: event.clientY,
      startX: event.clientX,
      startY: event.clientY,
      lastX: event.clientX,
      lastY: event.clientY,
      movedPx: 0,
    };

    if (!shouldBrush) {
      setIsPanning(true);
    } else if (sample && onBrushStamp) {
      onBrushStamp({
        lat: sample.lat,
        lon: sample.lon,
        strokeId,
        flattenAnchorM,
      });
    }
  };

  const handlePointerMove = (event: React.PointerEvent<HTMLCanvasElement>) => {
    const canvas = canvasRef.current;
    if (canvas) {
      const rect = canvas.getBoundingClientRect();
      setCursorLocal({
        x: event.clientX - rect.left,
        y: event.clientY - rect.top,
      });

      const drag = dragRef.current;
      if (drag && drag.pointerId === event.pointerId) {
        const dx = event.clientX - drag.lastX;
        const dy = event.clientY - drag.lastY;
        drag.lastX = event.clientX;
        drag.lastY = event.clientY;
        drag.movedPx += Math.hypot(dx, dy);

        if (drag.mode === "brush" && onBrushStamp) {
          const distSinceStamp = Math.hypot(
            event.clientX - drag.lastStampX,
            event.clientY - drag.lastStampY,
          );
          const minStepPx = Math.max(4, brushRadiusPx * 0.22);
          if (distSinceStamp >= minStepPx) {
            const sample = sampleAtClientPos(event.clientX, event.clientY);
            if (sample) {
              drag.lastStampX = event.clientX;
              drag.lastStampY = event.clientY;
              onBrushStamp({
                lat: sample.lat,
                lon: sample.lon,
                strokeId: drag.strokeId,
                flattenAnchorM: drag.flattenAnchorM,
              });
            }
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
    const wasInspectClick = drag.mode === "pan" && event.button === 0 && drag.movedPx < 5;
    dragRef.current = null;
    setIsPanning(false);

    if (wasInspectClick) {
      const sample = sampleAtClientPos(event.clientX, event.clientY);
      if (sample) {
        onSelectPoint(sample.lat, sample.lon);
      }
    }
  };

  const handleWheel = (event: React.WheelEvent<HTMLCanvasElement>) => {
    event.preventDefault();
    const canvas = canvasRef.current;
    if (!canvas) return;
    const rect = canvas.getBoundingClientRect();
    if (rect.width <= 0 || rect.height <= 0) return;

    const factor = Math.exp(-event.deltaY * 0.0014);
    if (viewMode === "2d") {
      const nx = (event.clientX - rect.left) / rect.width;
      const ny = (event.clientY - rect.top) / rect.height;
      const aspect = rect.width / rect.height;

      setCam2d((prev) => {
        const nextZoom = Math.max(0.85, Math.min(16, prev.zoom * factor));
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
        distance: Math.max(1.32, Math.min(4.8, prev.distance / factor)),
      }));
    }
  };

  // Brush reticle screen radius derived from physical km radius at current zoom
  let brushRadiusPx = 0;
  if (isBrushMode && viewport.width > 0 && viewport.height > 0) {
    const aspect = viewport.width / viewport.height;
    const { halfLatDeg } = worldHalfSpan2D(aspect, cam2d.zoom);
    const radiusDeg = brushRadiusKm / KM_PER_DEG_LAT;
    brushRadiusPx = Math.max(8, Math.min(260, (radiusDeg / halfLatDeg) * (viewport.height * 0.5)));
  }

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

  const legendGradientCss = useMemo(() => {
    if (lutPreview.mode === 2) return null;
    const stops: string[] = [];
    const sampleCount = 12;
    for (let i = 0; i <= sampleCount; i++) {
      const idx = Math.round((i / sampleCount) * 255);
      const o = idx * 4;
      const r = lutPreview.lutRgba[o] ?? 0;
      const g = lutPreview.lutRgba[o + 1] ?? 0;
      const b = lutPreview.lutRgba[o + 2] ?? 0;
      stops.push(`rgb(${r},${g},${b}) ${(i / sampleCount) * 100}%`);
    }
    return `linear-gradient(to right, ${stops.join(", ")})`;
  }, [lutPreview]);

  const cursorClass = isPanning
    ? "cursor-grabbing"
    : spacePanActive
      ? "cursor-grab"
      : isBrushMode
        ? "cursor-none"
        : "cursor-crosshair";

  return (
    <div
      ref={containerRef}
      className="relative h-full w-full overflow-hidden bg-slate-950 select-none"
    >
      <canvas
        ref={canvasRef}
        data-testid="map-webgl-canvas"
        data-view-mode={viewMode}
        data-rendered-layer={dataBuffer ? layer : ""}
        data-camera-lon={cam2d.centerLon.toFixed(1)}
        data-camera-zoom={cam2d.zoom.toFixed(2)}
        className={`block h-full w-full ${cursorClass}`}
        onContextMenu={(e) => e.preventDefault()}
        onPointerDown={handlePointerDown}
        onPointerMove={handlePointerMove}
        onPointerUp={handlePointerUp}
        onPointerCancel={handlePointerUp}
        onPointerLeave={() => {
          setCursorLocal(null);
          onHover(null);
        }}
        onWheel={handleWheel}
      />

      {glError && (
        <div
          role="alert"
          className="absolute inset-4 flex items-center justify-center rounded-lg border border-rose-800 bg-rose-950/90 p-6 text-sm text-rose-200"
        >
          WebGL2 initialization failed: {glError}
        </div>
      )}

      {/* Physically Scaled Sculpting Brush Cursor Reticle */}
      {isBrushMode && cursorLocal && brushRadiusPx > 0 && (
        <div
          data-testid="brush-reticle"
          className="pointer-events-none absolute -translate-x-1/2 -translate-y-1/2 rounded-full border border-sky-300/90 bg-sky-400/10 shadow-[0_0_0_1px_rgba(2,6,23,0.7)]"
          style={{
            left: `${cursorLocal.x}px`,
            top: `${cursorLocal.y}px`,
            width: `${brushRadiusPx * 2}px`,
            height: `${brushRadiusPx * 2}px`,
          }}
        >
          <div className="absolute top-1/2 left-1/2 h-1 w-1 -translate-x-1/2 -translate-y-1/2 rounded-full bg-white" />
        </div>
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
          <div className="h-3.5 w-3.5 rounded-full border-2 border-white bg-amber-400 shadow-[0_0_8px_rgba(0,0,0,0.85)]" />
        </div>
      )}

      {/* Unified Bottom HUD Strip (Legend | Optional Timeline | Zoom Controls) — zero overlap */}
      <div
        style={{ left: `${hudInsetLeftPx}px`, right: `${hudInsetRightPx}px` }}
        className={`pointer-events-none absolute bottom-3 flex items-end justify-between gap-2 ${
          hudTransitionDisabled ? "" : "transition-[left,right] duration-150"
        }`}
      >
        {/* Active Layer Colorscale Legend */}
        <div
          data-testid="map-legend"
          className="flex shrink-0 flex-col gap-1 rounded-lg border border-slate-700/70 bg-slate-950/82 px-2.5 py-1.5 text-[11px] text-slate-200 shadow-xl backdrop-blur-md"
        >
          <div className="flex items-center justify-between gap-3 font-medium">
            <span>{spec.label}</span>
            <span className="font-mono text-[10px] text-slate-400 uppercase">
              {viewMode === "2d" ? `${cam2d.zoom.toFixed(1)}×` : "3D"}
            </span>
          </div>
          {legendGradientCss ? (
            <>
              <div
                className="h-1.5 w-32 rounded-xs border border-slate-700/80"
                style={{ background: legendGradientCss }}
              />
              <div className="flex justify-between font-mono text-[9px] text-slate-400">
                <span>{lutPreview.legendMinLabel}</span>
                <span>{lutPreview.legendMaxLabel}</span>
              </div>
            </>
          ) : (
            <div className="text-[10px] text-slate-400">{lutPreview.legendMinLabel}</div>
          )}
        </div>

        {/* Center Slot (e.g. TimelineBar) */}
        {bottomCenterSlot && (
          <div className="pointer-events-auto min-w-0 max-w-full overflow-x-auto">
            {bottomCenterSlot}
          </div>
        )}

        {/* Viewport Navigation Controls */}
        <div className="pointer-events-auto flex shrink-0 items-center gap-0.5 rounded-lg border border-slate-700/70 bg-slate-950/82 p-1 shadow-xl backdrop-blur-md">
          <button
            type="button"
            title="Zoom in (+)"
            data-testid="zoom-in-btn"
            onClick={() => zoomStep(1.45)}
            className="rounded p-1.5 text-slate-300 hover:bg-slate-800 hover:text-white"
          >
            <Plus className="h-3.5 w-3.5" />
          </button>
          <button
            type="button"
            title="Zoom out (-)"
            data-testid="zoom-out-btn"
            onClick={() => zoomStep(1 / 1.45)}
            className="rounded p-1.5 text-slate-300 hover:bg-slate-800 hover:text-white"
          >
            <Minus className="h-3.5 w-3.5" />
          </button>
          <button
            type="button"
            title="Reset camera (0)"
            data-testid="reset-view-btn"
            onClick={resetCamera}
            className="rounded p-1.5 text-slate-300 hover:bg-slate-800 hover:text-white"
          >
            <Maximize2 className="h-3.5 w-3.5" />
          </button>
        </div>
      </div>
    </div>
  );
}
