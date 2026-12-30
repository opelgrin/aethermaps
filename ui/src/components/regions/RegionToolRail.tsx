import { memo } from "react";
import * as Tooltip from "@radix-ui/react-tooltip";
import { ArrowLeft, HelpCircle, Layers, PanelRight } from "lucide-react";

import { RailButton } from "../ToolRail";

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
    <Tooltip.Provider delayDuration={250}>
      <nav
        aria-label="Regional map tools"
        data-testid="region-tool-rail"
        className="pointer-events-auto flex flex-col items-center gap-1 rounded-md border border-line-strong/80 bg-panel/92 p-1.5 shadow-atlas backdrop-blur-md"
      >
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
        <div className="my-1 h-px w-5 bg-line" />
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
        <RailButton
          testId="region-shortcuts-btn"
          active={false}
          label="Keyboard Shortcuts"
          hotkey="?"
          description="View all editor hotkeys"
          onClick={onOpenShortcuts}
        >
          <HelpCircle className="h-4 w-4" />
        </RailButton>
      </nav>
    </Tooltip.Provider>
  );
});
