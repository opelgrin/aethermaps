import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Maximize2, Minus, Plus } from "lucide-react";

import type { LayerId, RiverNetwork } from "../bridge";
import { LAYER_SPECS } from "../bridge";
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

interface VectorFieldData {
  u: ArrayBuffer;
  v: ArrayBuffer;
  width: number;
  height: number;
}

interface WebGLMapCanvasProps {
  viewMode: ViewMode;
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
  onHover: (sample: HoverSample | null) => void;
  onSelectPoint: (lat: number, lon: number) => void;
}

interface DragState {
  pointerId: number;
  startX: number;
  startY: number;
  lastX: number;
  lastY: number;
  movedPx: number;
}

export function WebGLMapCanvas({
  viewMode,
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
  onHover,
  onSelectPoint,
}: WebGLMapCanvasProps) {
  const containerRef = useRef<HTMLDivElement | null>(null);
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const rendererRef = useRef<MapRenderer | null>(null);
  const dragRef = useRef<DragState | null>(null);

  const [viewport, setViewport] = useState<{ width: number; height: number; dpr: number }>({
    width: 0,
    height: 0,
    dpr: 1,
  });
  const [cam2d, setCam2d] = useState<Camera2D>(DEFAULT_CAMERA_2D);
  const [cam3d, setCam3d] = useState<Camera3D>(DEFAULT_CAMERA_3D);
  const [glError, setGlError] = useState<string | null>(null);
  const [isDragging, setIsDragging] = useState(false);

  const spec = LAYER_SPECS[layer];
  const lutPreview = useMemo(() => buildLayerLut(layer, month !== null), [layer, month]);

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
    if (event.button !== 0) return;
    event.currentTarget.setPointerCapture(event.pointerId);
    dragRef.current = {
      pointerId: event.pointerId,
      startX: event.clientX,
      startY: event.clientY,
      lastX: event.clientX,
      lastY: event.clientY,
      movedPx: 0,
    };
    setIsDragging(true);
  };

  const handlePointerMove = (event: React.PointerEvent<HTMLCanvasElement>) => {
    const drag = dragRef.current;
    const canvas = canvasRef.current;
    if (drag && drag.pointerId === event.pointerId && canvas) {
      const dx = event.clientX - drag.lastX;
      const dy = event.clientY - drag.lastY;
      drag.lastX = event.clientX;
      drag.lastY = event.clientY;
      drag.movedPx += Math.hypot(dx, dy);

      const rect = canvas.getBoundingClientRect();
      if (rect.width > 0 && rect.height > 0) {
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

    onHover(sampleAtClientPos(event.clientX, event.clientY));
  };

  const handlePointerUp = (event: React.PointerEvent<HTMLCanvasElement>) => {
    const drag = dragRef.current;
    if (!drag || drag.pointerId !== event.pointerId) return;
    if (event.currentTarget.hasPointerCapture(event.pointerId)) {
      event.currentTarget.releasePointerCapture(event.pointerId);
    }
    const wasClick = drag.movedPx < 5;
    dragRef.current = null;
    setIsDragging(false);

    if (wasClick) {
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
        distance: Math.max(1.32, Math.min(4.6, prev.distance / factor)),
      }));
    }
  };

  const zoomStep = (multiplier: number) => {
    if (viewMode === "2d") {
      setCam2d((prev) => ({
        ...prev,
        zoom: Math.max(0.85, Math.min(16, prev.zoom * multiplier)),
      }));
    } else {
      setCam3d((prev) => ({
        ...prev,
        distance: Math.max(1.32, Math.min(4.6, prev.distance / multiplier)),
      }));
    }
  };

  const resetCamera = () => {
    if (viewMode === "2d") {
      setCam2d(DEFAULT_CAMERA_2D);
    } else {
      setCam3d(DEFAULT_CAMERA_3D);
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
        className={`block h-full w-full ${isDragging ? "cursor-grabbing" : "cursor-crosshair"}`}
        onPointerDown={handlePointerDown}
        onPointerMove={handlePointerMove}
        onPointerUp={handlePointerUp}
        onPointerCancel={handlePointerUp}
        onPointerLeave={() => onHover(null)}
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

      {/* Active Layer Colorscale Legend */}
      <div
        data-testid="map-legend"
        className="pointer-events-none absolute bottom-3 left-3 flex flex-col gap-1 rounded-md border border-slate-800/90 bg-slate-950/80 px-3 py-2 text-[11px] text-slate-200 shadow-lg backdrop-blur-xs"
      >
        <div className="flex items-center justify-between gap-4 font-medium">
          <span>{spec.label}</span>
          <span className="font-mono text-[10px] text-slate-400 uppercase">
            {viewMode === "2d"
              ? `${cam2d.zoom.toFixed(1)}× · ${cam2d.centerLon.toFixed(0)}°E`
              : "3D Globe"}
          </span>
        </div>
        {legendGradientCss ? (
          <>
            <div
              className="h-2 w-44 rounded-xs border border-slate-700/80"
              style={{ background: legendGradientCss }}
            />
            <div className="flex justify-between font-mono text-[10px] text-slate-400">
              <span>{lutPreview.legendMinLabel}</span>
              <span>{lutPreview.legendMaxLabel}</span>
            </div>
          </>
        ) : (
          <div className="text-[10px] text-slate-400">
            {lutPreview.legendMinLabel} · Click map to inspect
          </div>
        )}
      </div>

      {/* Viewport Navigation Controls */}
      <div className="absolute right-3 bottom-3 flex items-center gap-1 rounded-md border border-slate-800/90 bg-slate-950/80 p-1 shadow-lg backdrop-blur-xs">
        <button
          type="button"
          title="Zoom in"
          data-testid="zoom-in-btn"
          onClick={() => zoomStep(1.45)}
          className="rounded p-1.5 text-slate-300 hover:bg-slate-800 hover:text-white"
        >
          <Plus className="h-3.5 w-3.5" />
        </button>
        <button
          type="button"
          title="Zoom out"
          data-testid="zoom-out-btn"
          onClick={() => zoomStep(1 / 1.45)}
          className="rounded p-1.5 text-slate-300 hover:bg-slate-800 hover:text-white"
        >
          <Minus className="h-3.5 w-3.5" />
        </button>
        <button
          type="button"
          title="Reset camera"
          data-testid="reset-view-btn"
          onClick={resetCamera}
          className="rounded p-1.5 text-slate-300 hover:bg-slate-800 hover:text-white"
        >
          <Maximize2 className="h-3.5 w-3.5" />
        </button>
      </div>
    </div>
  );
}
