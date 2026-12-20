import { memo, useMemo } from "react";
import { Maximize2, Minus, Plus } from "lucide-react";

import type { LayerShaderParams } from "../webgl/luts";
import type { ViewMode } from "../webgl/types";

interface MapHudOverlayProps {
  layerLabel: string;
  viewMode: ViewMode;
  zoom2d: number;
  lutPreview: LayerShaderParams;
  hudInsetLeftPx: number;
  hudInsetRightPx: number;
  hudTransitionDisabled: boolean;
  bottomCenterSlot?: React.ReactNode;
  onZoomIn: () => void;
  onZoomOut: () => void;
  onResetCamera: () => void;
}

export const MapHudOverlay = memo(function MapHudOverlay({
  layerLabel,
  viewMode,
  zoom2d,
  lutPreview,
  hudInsetLeftPx,
  hudInsetRightPx,
  hudTransitionDisabled,
  bottomCenterSlot,
  onZoomIn,
  onZoomOut,
  onResetCamera,
}: MapHudOverlayProps) {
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
          <span>{layerLabel}</span>
          <span className="font-mono text-[10px] text-slate-400 uppercase">
            {viewMode === "2d" ? `${zoom2d.toFixed(1)}×` : "3D"}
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
          onClick={onZoomIn}
          className="rounded p-1.5 text-slate-300 hover:bg-slate-800 hover:text-white"
        >
          <Plus className="h-3.5 w-3.5" />
        </button>
        <button
          type="button"
          title="Zoom out (-)"
          data-testid="zoom-out-btn"
          onClick={onZoomOut}
          className="rounded p-1.5 text-slate-300 hover:bg-slate-800 hover:text-white"
        >
          <Minus className="h-3.5 w-3.5" />
        </button>
        <button
          type="button"
          title="Reset camera (0)"
          data-testid="reset-view-btn"
          onClick={onResetCamera}
          className="rounded p-1.5 text-slate-300 hover:bg-slate-800 hover:text-white"
        >
          <Maximize2 className="h-3.5 w-3.5" />
        </button>
      </div>
    </div>
  );
});
