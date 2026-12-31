import { memo } from "react";
import { ArrowLeft, Layers, PanelRight } from "lucide-react";

import { RailButton, RailDivider, RailShell, ShortcutsRailButton } from "../ToolRail";

interface RegionToolRailProps {
  layersOpen: boolean;
  inspectorOpen: boolean;
  onLeave: () => void;
  onToggleLayers: () => void;
  onToggleInspector: () => void;
  onOpenShortcuts: () => void;
}

/** Tools beside a regional map, in place of those that change the world. */
export const RegionToolRail = memo(function RegionToolRail({
  layersOpen,
  inspectorOpen,
  onLeave,
  onToggleLayers,
  onToggleInspector,
  onOpenShortcuts,
}: RegionToolRailProps) {
  return (
    <RailShell label="Regional map tools" testId="region-tool-rail">
      <RailButton
        testId="region-leave-btn"
        active={false}
        label="Back to World"
        hotkey="R"
        description="Return to the world map. This map stays open until you make another"
        onClick={onLeave}
      >
        <ArrowLeft className="h-4 w-4" />
      </RailButton>
      <RailDivider />
      <RailButton
        testId="region-layers-btn"
        active={layersOpen}
        subtleActive
        label="Layers & Overlays"
        hotkey="L"
        description="Switch data layer and map overlays"
        onClick={onToggleLayers}
      >
        <Layers className="h-4 w-4" />
      </RailButton>
      <RailButton
        testId="region-inspector-btn"
        active={inspectorOpen}
        subtleActive
        label="Inspector"
        hotkey="I"
        description="Show or hide the climate of the cell you clicked"
        onClick={onToggleInspector}
      >
        <PanelRight className="h-4 w-4" />
      </RailButton>
      <ShortcutsRailButton testId="region-shortcuts-btn" onClick={onOpenShortcuts} />
    </RailShell>
  );
});
