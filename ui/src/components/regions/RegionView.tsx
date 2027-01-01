import { useMemo, type Ref } from "react";

import type { PoliticalMap, RegionMeta } from "../../bridge";
import type { RegionMap } from "../../hooks/useRegionMap";
import type { usePanelLayout } from "../../hooks/usePanelLayout";
import type { RealmsPick, RegionalPick } from "../../lib/realmSelection";
import type { RenderPreferences } from "../../lib/renderQuality";
import type { ResolvedTheme } from "../../lib/theme";
import type { OverlayOptions } from "../../webgl/types";
import { LayerSwitcherPopover } from "../LayerSwitcherPopover";
import { REALMS_PANEL_WIDTH_PX } from "../realms/RealmsPanel";
import { TimelineBar } from "../TimelineBar";
import type { HoverSample } from "../WebGLMapCanvas";
import { RegionInspectorPanel } from "./RegionInspectorPanel";
import { RegionMapCanvas, type RegionCanvasHandle } from "./RegionMapCanvas";
import { RegionRealmsOptionsBar } from "./RegionRealmsOptionsBar";
import { RegionRealmsPanel } from "./RegionRealmsPanel";
import { RegionRealmsToolRail } from "./RegionRealmsToolRail";
import { RegionToolRail } from "./RegionToolRail";

interface RegionViewProps {
  canvasRef: Ref<RegionCanvasHandle>;
  region: RegionMeta;
  map: RegionMap;
  worldPolitical: PoliticalMap | null;
  layout: ReturnType<typeof usePanelLayout>;
  overlays: OverlayOptions;
  theme: ResolvedTheme;
  rendering: RenderPreferences;
  onToggleOverlay: (key: keyof OverlayOptions) => void;
  onHover: (sample: HoverSample | null) => void;
  onLeave: () => void;
  onLocate: (pick: RegionalPick) => void;
  /** Goes to the world map to edit a part of it there. */
  onEditOnWorldMap: (pick: RealmsPick) => void;
  onOpenShortcuts: () => void;
}

/** A finished regional map with its tools and panels, matching the world map's Browse vs Edit modes. */
export function RegionView({
  canvasRef,
  region,
  map,
  worldPolitical,
  layout,
  overlays,
  theme,
  rendering,
  onToggleOverlay,
  onHover,
  onLeave,
  onLocate,
  onEditOnWorldMap,
  onOpenShortcuts,
}: RegionViewProps) {
  const { layer, selectLayer, hasMonths, month, playing, pickMonth, togglePlaying } = map;
  const { closeLayersPopover, toggleLayersPopover } = layout;
  const hasRealms = worldPolitical !== null;
  const editingRealms = hasRealms && map.editingRealms;
  const hudInsetRightPx = editingRealms ? REALMS_PANEL_WIDTH_PX + 24 : layout.hudInsetRightPx;

  const popover = useMemo(
    () => (
      <LayerSwitcherPopover
        regional
        hasSimulation
        hasRealms={hasRealms}
        activeLayer={layer}
        overlays={overlays}
        onSelectLayer={selectLayer}
        onToggleOverlay={onToggleOverlay}
        onClose={closeLayersPopover}
      />
    ),
    [closeLayersPopover, hasRealms, layer, onToggleOverlay, overlays, selectLayer],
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
        worldPolitical={worldPolitical}
        regionRealms={map.regionRealms}
        selection={map.selection}
        selectedProvinces={map.selectedProvinces}
        overlays={overlays}
        theme={theme}
        rendering={rendering}
        playing={playing}
        pin={editingRealms ? null : map.pin}
        hudInsetLeftPx={layout.hudInsetLeftPx}
        hudInsetRightPx={hudInsetRightPx}
        hudTransitionDisabled={layout.resizing}
        layerPopoverOpen={layout.layersPopoverOpen}
        layerPopoverContent={popover}
        onToggleLayerPopover={toggleLayersPopover}
        onCloseLayerPopover={closeLayersPopover}
        bottomCenterSlot={timeline}
        onHover={onHover}
        onClickMap={map.clickMap}
      />
      <div className="pointer-events-none absolute inset-0">
        <div className="absolute top-3 left-3 z-20">
          {editingRealms ? (
            <RegionRealmsToolRail
              tool={map.tool}
              disabled={map.realmsBusy}
              hasGenerated={map.regionRealms?.has_generated ?? false}
              layersPopoverOpen={layout.layersPopoverOpen}
              onSelectTool={map.setTool}
              onToggleLayersPopover={toggleLayersPopover}
              onOpenShortcuts={onOpenShortcuts}
            />
          ) : (
            <RegionToolRail
              layersOpen={layout.layersPopoverOpen}
              inspectorOpen={layout.rightPanelOpen}
              hasRealms={hasRealms}
              realmsOpen={false}
              realmsOutdated={map.regionRealms?.outdated ?? false}
              onLeave={onLeave}
              onToggleRealms={map.toggleEditRealms}
              onToggleLayers={toggleLayersPopover}
              onToggleInspector={layout.toggleRightPanel}
              onOpenShortcuts={onOpenShortcuts}
            />
          )}
        </div>

        {editingRealms && (
          <div
            style={{
              left: `${layout.hudInsetLeftPx}px`,
              right: `${hudInsetRightPx}px`,
            }}
            className={`@container pointer-events-none absolute top-3 z-20 flex flex-col items-center gap-2 ${
              layout.resizing ? "" : "transition-[left,right] duration-150"
            }`}
          >
            <RegionRealmsOptionsBar
              tool={map.tool}
              selection={map.selection}
              regionRealms={map.regionRealms}
              disabled={map.realmsBusy}
              onPutDown={map.putDownTool}
              onDone={map.leaveEditRealms}
            />
          </div>
        )}

        {editingRealms ? (
          <RegionRealmsPanel map={map} onLocate={onLocate} onEditOnWorldMap={onEditOnWorldMap} />
        ) : (
          layout.rightPanelOpen && (
            <RegionInspectorPanel
              widthPx={layout.rightPanelWidth}
              region={region}
              map={map}
              onLocate={onLocate}
              onEditOnWorldMap={onEditOnWorldMap}
              onClose={layout.closeRightPanel}
            />
          )
        )}
      </div>
    </div>
  );
}
