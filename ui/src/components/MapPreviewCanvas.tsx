import { useEffect, useRef } from "react";

import type { LayerId } from "../bridge";
import { LAYER_SPECS } from "../bridge";
import { decodeRasterToRgba, normalizedUvToLatLon } from "../lib/colorscales";

export interface HoverSample {
  lat: number;
  lon: number;
  value: number;
  elevationM: number | null;
}

interface MapPreviewCanvasProps {
  layer: LayerId;
  month: number | null;
  width: number;
  height: number;
  buffer: ArrayBuffer | null;
  elevationBuffer: ArrayBuffer | null;
  pinnedPoint: { lat: number; lon: number } | null;
  onHover: (sample: HoverSample | null) => void;
  onSelectPoint: (lat: number, lon: number) => void;
}

export function MapPreviewCanvas({
  layer,
  month,
  width,
  height,
  buffer,
  elevationBuffer,
  pinnedPoint,
  onHover,
  onSelectPoint,
}: MapPreviewCanvasProps) {
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const spec = LAYER_SPECS[layer];

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas || !buffer || width <= 0 || height <= 0) {
      return;
    }
    const ctx = canvas.getContext("2d");
    if (!ctx) {
      return;
    }
    canvas.width = width;
    canvas.height = height;

    const rgba = decodeRasterToRgba(
      buffer,
      width,
      height,
      spec.dtype,
      layer,
      month !== null,
      spec.grid === "edit" ? (elevationBuffer ?? undefined) : undefined,
    );
    const imageData = new ImageData(new Uint8ClampedArray(rgba), width, height);
    ctx.putImageData(imageData, 0, 0);
  }, [buffer, elevationBuffer, height, layer, month, spec.dtype, spec.grid, width]);

  const sampleAtEvent = (
    event: React.MouseEvent<HTMLCanvasElement>,
  ): HoverSample | null => {
    const canvas = canvasRef.current;
    if (!canvas || !buffer || width <= 0 || height <= 0) {
      return null;
    }
    const rect = canvas.getBoundingClientRect();
    if (rect.width <= 0 || rect.height <= 0) {
      return null;
    }
    const u = (event.clientX - rect.left) / rect.width;
    const v = (event.clientY - rect.top) / rect.height;
    const { lat, lon } = normalizedUvToLatLon(u, v);

    const x = Math.max(0, Math.min(width - 1, Math.floor(u * width)));
    const y = Math.max(0, Math.min(height - 1, Math.floor(v * height)));
    const idx = y * width + x;

    let value = 0;
    if (spec.dtype === "u8") {
      value = new Uint8Array(buffer)[idx] ?? 0;
    } else {
      value = new Float32Array(buffer)[idx] ?? 0;
    }

    let elevationM: number | null = null;
    if (elevationBuffer && spec.grid === "edit") {
      elevationM = new Float32Array(elevationBuffer)[idx] ?? null;
    }

    return { lat, lon, value, elevationM };
  };

  const pinLeftPct = pinnedPoint ? ((pinnedPoint.lon + 180) / 360) * 100 : null;
  const pinTopPct = pinnedPoint ? ((90 - pinnedPoint.lat) / 180) * 100 : null;

  return (
    <div className="relative flex h-full w-full items-center justify-center bg-slate-950 p-4">
      <div className="relative aspect-[2/1] max-h-full w-full max-w-full overflow-hidden rounded-lg border border-slate-800 bg-slate-900 shadow-2xl">
        <canvas
          ref={canvasRef}
          data-testid="map-preview-canvas"
          data-rendered-layer={buffer ? layer : ""}
          className="h-full w-full cursor-crosshair object-contain"
          style={{ imageRendering: spec.grid === "sim" ? "pixelated" : "auto" }}
          onMouseMove={(e) => onHover(sampleAtEvent(e))}
          onMouseLeave={() => onHover(null)}
          onClick={(e) => {
            const sample = sampleAtEvent(e);
            if (sample) {
              onSelectPoint(sample.lat, sample.lon);
            }
          }}
        />
        {pinLeftPct !== null && pinTopPct !== null && (
          <div
            data-testid="pinned-marker"
            className="pointer-events-none absolute -translate-x-1/2 -translate-y-1/2"
            style={{ left: `${pinLeftPct}%`, top: `${pinTopPct}%` }}
          >
            <div className="h-3.5 w-3.5 rounded-full border-2 border-white bg-amber-400 shadow" />
          </div>
        )}
        <div className="pointer-events-none absolute bottom-2 left-2 rounded bg-slate-950/80 px-2 py-1 text-[11px] font-medium text-slate-300 backdrop-blur-xs">
          Equirectangular Binary IPC Preview · WebGL2 Shader Pipeline in Milestone 2.2
        </div>
      </div>
    </div>
  );
}
