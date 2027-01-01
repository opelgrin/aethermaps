import { memo, useCallback, useMemo, useState } from "react";
import { ChevronUp, Layers, Maximize2, Minus, Plus } from "lucide-react";

import type { LayerShaderParams } from "../webgl/luts";
import type { ViewMode } from "../webgl/types";
import { BoundaryLegend } from "./plates/PlateInfoPanel";
import { ClassKey, type ClassKeyData } from "./ClassKey";
import { PoliticalKey } from "./PoliticalKey";

export interface PoliticalKeyData {
  showCities: boolean;
  showRoutes: boolean;
  hasFloodedCities: boolean;
  regional?: boolean;
}

interface MapHudOverlayProps {
  /** Shown in place of the layer legend and its layer switcher. */
  legend?: React.ReactNode;
  layerLabel: string;
  viewMode: ViewMode;
  zoom2d: number;
  lutPreview: LayerShaderParams;
  /** Legend endpoint labels in the active display unit. */
  legendMinLabel: string;
  legendMaxLabel: string;
  /** Colour key contents; `null` unless a layer with a class key is showing. */
  classKey?: ClassKeyData | null;
  /** Symbol key for political cities and routes; shown when no class key is visible. */
  politicalKey?: PoliticalKeyData | null;
  /** Whether the read-only plate boundary key is shown. */
  showBoundaryKey?: boolean;
  hudInsetLeftPx: number;
  hudInsetRightPx: number;
  hudTransitionDisabled: boolean;
  layerPopoverOpen?: boolean;
  layerPopoverContent?: React.ReactNode;
  onToggleLayerPopover?: () => void;
  onCloseLayerPopover?: () => void;
  bottomCenterSlot?: React.ReactNode;
  onZoomIn: () => void;
  onZoomOut: () => void;
  onResetCamera: () => void;
}

export const MapHudOverlay = memo(function MapHudOverlay({
  legend,
  layerLabel,
  viewMode,
  zoom2d,
  lutPreview,
  legendMinLabel,
  legendMaxLabel,
  classKey = null,
  politicalKey = null,
  showBoundaryKey = false,
  hudInsetLeftPx,
  hudInsetRightPx,
  hudTransitionDisabled,
  layerPopoverOpen = false,
  layerPopoverContent,
  onToggleLayerPopover,
  onCloseLayerPopover,
  bottomCenterSlot,
  onZoomIn,
  onZoomOut,
  onResetCamera,
}: MapHudOverlayProps) {
  const [keyOpen, setKeyOpen] = useState(true);
  const toggleKey = useCallback(() => setKeyOpen((open) => !open), []);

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
    <>
      {layerPopoverOpen && layerPopoverContent && (
        <>
          <div
            aria-hidden="true"
            className="fixed inset-0 z-30"
            onClick={onCloseLayerPopover}
          />
          <div
            style={{ left: `${hudInsetLeftPx}px` }}
            className="pointer-events-auto absolute top-3 z-40"
          >
            {layerPopoverContent}
          </div>
        </>
      )}
      <div
        style={{ left: `${hudInsetLeftPx}px`, right: `${hudInsetRightPx}px` }}
        className={`pointer-events-none absolute bottom-3 flex items-end justify-between gap-2 ${
          hudTransitionDisabled ? "" : "transition-[left,right] duration-150"
        }`}
      >
        {/* Engraved Map-Collar Active Layer Legend */}
        <div className="pointer-events-auto relative shrink-0">
          {legend ?? (
            <>
              {!layerPopoverOpen &&
                (showBoundaryKey ||
                  (classKey && classKey.presentIds.size > 0) ||
                  (!classKey && politicalKey && (politicalKey.showCities || politicalKey.showRoutes))) && (
                  <div className="absolute bottom-full left-0 mb-2 flex flex-col items-start gap-2">
                    {showBoundaryKey && <BoundaryLegend />}
                    {classKey && classKey.presentIds.size > 0 && (
                      <ClassKey {...classKey} open={keyOpen} onToggle={toggleKey} />
                    )}
                    {!classKey &&
                      politicalKey &&
                      (politicalKey.showCities || politicalKey.showRoutes) && (
                        <PoliticalKey {...politicalKey} open={keyOpen} onToggle={toggleKey} />
                      )}
                  </div>
                )}

              <button
              type="button"
              data-testid="map-legend"
              aria-haspopup="dialog"
              aria-expanded={layerPopoverOpen}
              title="Switch data layer & overlays (L)"
              onClick={onToggleLayerPopover}
              className={`relative z-40 flex flex-col gap-1 rounded-md border bg-panel/92 px-2.5 py-1.5 text-left text-[11px] text-ink shadow-atlas backdrop-blur-md transition ${
                layerPopoverOpen
                  ? "border-verdigris-line"
                  : "border-line-strong/80 hover:border-line-strong hover:bg-panel-raised/95"
              }`}
            >
              <div className="flex items-center justify-between gap-3 font-medium">
                <span className="flex items-center gap-1.5">
                  <Layers className="h-3 w-3 text-verdigris" />
                  <span>{layerLabel}</span>
                </span>
                <span className="flex items-center gap-1 font-mono text-[10px] text-ink-subtle uppercase">
                  <span>{viewMode === "2d" ? `${zoom2d.toFixed(1)}×` : "3D"}</span>
                  <ChevronUp
                    className={`h-3 w-3 transition-transform duration-150 ${
                      layerPopoverOpen ? "rotate-180 text-verdigris" : "text-ink-subtle"
                    }`}
                  />
                </span>
              </div>
              {legendGradientCss ? (
                <div className="flex flex-col gap-0.5">
                  <div
                    className="h-2 w-40 rounded-xs border border-line-strong/80"
                    style={{ background: legendGradientCss }}
                  />
                  {/* Engraved scale-collar tick marks */}
                  <div aria-hidden="true" className="flex justify-between px-px">
                    <span className="h-1 w-px bg-ink-subtle/70" />
                    <span className="h-0.5 w-px bg-ink-subtle/40" />
                    <span className="h-1 w-px bg-ink-subtle/60" />
                    <span className="h-0.5 w-px bg-ink-subtle/40" />
                    <span className="h-1 w-px bg-ink-subtle/70" />
                  </div>
                  <div className="flex justify-between font-mono text-[9px] text-ink-muted">
                    <span>{legendMinLabel}</span>
                    <span>{legendMaxLabel}</span>
                  </div>
                </div>
              ) : (
                <div className="font-mono text-[10px] text-ink-muted">
                  {legendMinLabel}
                </div>
              )}
            </button>
          </>
        )}
      </div>

      {/* Center Slot (e.g. TimelineBar) */}
      {bottomCenterSlot && (
        <div
          data-testid="hud-center"
          className="@container pointer-events-none min-w-0 flex-1 overflow-x-auto"
        >
          {bottomCenterSlot}
        </div>
      )}

      {/* Viewport Navigation Controls */}
      <div className="pointer-events-auto flex shrink-0 items-center gap-0.5 rounded-md border border-line-strong/80 bg-panel/92 p-1 shadow-atlas backdrop-blur-md">
        <button
          type="button"
          title="Zoom in (+)"
          data-testid="zoom-in-btn"
          onClick={onZoomIn}
          className="rounded-xs p-1.5 text-ink-muted transition hover:bg-hover hover:text-ink"
        >
          <Plus className="h-3.5 w-3.5" />
        </button>
        <button
          type="button"
          title="Zoom out (-)"
          data-testid="zoom-out-btn"
          onClick={onZoomOut}
          className="rounded-xs p-1.5 text-ink-muted transition hover:bg-hover hover:text-ink"
        >
          <Minus className="h-3.5 w-3.5" />
        </button>
        <div className="mx-0.5 h-3.5 w-px bg-line" />
        <button
          type="button"
          title="Reset camera (0)"
          data-testid="reset-view-btn"
          onClick={onResetCamera}
          className="rounded-xs p-1.5 text-ink-muted transition hover:bg-hover hover:text-ink"
        >
          <Maximize2 className="h-3.5 w-3.5" />
        </button>
      </div>
    </div>
    </>
  );
});
