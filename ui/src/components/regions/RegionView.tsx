import { useMemo, type Ref } from "react";

import type { RegionMeta } from "../../bridge";
import type { RegionMap } from "../../hooks/useRegionMap";
import type { usePanelLayout } from "../../hooks/usePanelLayout";
import type { RenderPreferences } from "../../lib/renderQuality";
import type { ResolvedTheme } from "../../lib/theme";
import type { OverlayOptions } from "../../webgl/types";
import { LayerSwitcherPopover } from "../LayerSwitcherPopover";
import { TimelineBar } from "../TimelineBar";
import type { HoverSample } from "../WebGLMapCanvas";
import { RegionInspectorPanel } from "./RegionInspectorPanel";
import { RegionMapCanvas, type RegionCanvasHandle } from "./RegionMapCanvas";
import { RegionToolRail } from "./RegionToolRail";

interface RegionViewProps {
  canvasRef: Ref<RegionCanvasHandle>;
  region: RegionMeta;
  map: RegionMap;
  layout: ReturnType<typeof usePanelLayout>;
  overlays: OverlayOptions;
  theme: ResolvedTheme;
  rendering: RenderPreferences;
  onToggleOverlay: (key: keyof OverlayOptions) => void;
  onHover: (sample: HoverSample | null) => void;
  onLeave: () => void;
  onOpenShortcuts: () => void;
}

/** A finished regional map with its tools and panels, in place of the world map. */
export function RegionView({
  canvasRef,
  region,
  map,
  layout,
  overlays,
  theme,
  rendering,
  onToggleOverlay,
  onHover,
  onLeave,
  onOpenShortcuts,
}: RegionViewProps) {
  const { layer, selectLayer, hasMonths, month, playing, pickMonth, togglePlaying } = map;
  const { closeLayersPopover, toggleLayersPopover } = layout;
  const popover = useMemo(
    () => (
      <LayerSwitcherPopover
        regional
        hasSimulation
        activeLayer={layer}
        overlays={overlays}
        onSelectLayer={selectLayer}
        onToggleOverlay={onToggleOverlay}
        onClose={closeLayersPopover}
      />
    ),
    [closeLayersPopover, layer, onToggleOverlay, overlays, selectLayer],
  );
  const timeline = useMemo(
    () =>
      hasMonths ? (
        <TimelineBar
          selectedMonth={month}
          playing={playing}
          onSelectMonth={pickMonth}
          onTogglePlay={togglePlaying}
        />
      ) : null,
    [hasMonths, month, pickMonth, playing, togglePlaying],
  );
  return (
    <div data-testid="region-view" className="absolute inset-0">
      <RegionMapCanvas
        // Another map starts out with all of it in view.
        key={region.revision}
        ref={canvasRef}
        region={region}
        surface={map.surface}
        raster={map.raster}
        overlays={overlays}
        theme={theme}
        rendering={rendering}
        playing={playing}
        pin={map.pin}
        hudInsetLeftPx={layout.hudInsetLeftPx}
        hudInsetRightPx={layout.hudInsetRightPx}
        hudTransitionDisabled={layout.resizing}
        layerPopoverOpen={layout.layersPopoverOpen}
        layerPopoverContent={popover}
        onToggleLayerPopover={toggleLayersPopover}
        onCloseLayerPopover={closeLayersPopover}
        bottomCenterSlot={timeline}
        onHover={onHover}
        onSelectPoint={map.inspect}
      />
      <div className="pointer-events-none absolute inset-0">
        <div className="absolute top-3 left-3 z-20">
          <RegionToolRail
            layersOpen={layout.layersPopoverOpen}
            inspectorOpen={layout.rightPanelOpen}
            onLeave={onLeave}
            onToggleLayers={toggleLayersPopover}
            onToggleInspector={layout.toggleRightPanel}
            onOpenShortcuts={onOpenShortcuts}
          />
        </div>
        {layout.rightPanelOpen && (
          <RegionInspectorPanel
            widthPx={layout.rightPanelWidth}
            region={region}
            report={map.report}
            month={month}
            lastMonth={map.lastMonth}
            onSelectMonth={pickMonth}
            onClose={layout.closeRightPanel}
          />
        )}
      </div>
    </div>
  );
}
