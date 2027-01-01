import { memo } from "react";
import { ArrowLeft, Crown, Hand, Layers, PanelRight } from "lucide-react";

import { RailButton, RailDivider, RailShell, ShortcutsRailButton } from "../ToolRail";

interface RegionToolRailProps {
  layersOpen: boolean;
  inspectorOpen: boolean;
  hasRealms: boolean;
  realmsOpen: boolean;
  realmsOutdated: boolean;
  onLeave: () => void;
  onToggleRealms: () => void;
  onToggleLayers: () => void;
  onToggleInspector: () => void;
  onOpenShortcuts: () => void;
}

/** Tools beside a regional map, matching the world map's `ToolRail`. */
export const RegionToolRail = memo(function RegionToolRail({
  layersOpen,
  inspectorOpen,
  hasRealms,
  realmsOpen,
  realmsOutdated,
  onLeave,
  onToggleRealms,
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
      {/* Always in hand: the tools that change settlements have a rail of their own. */}
      <RailButton
        testId="region-tool-inspect"
        active
        label="Inspect & Pan"
        hotkey="V"
        description="Drag to pan, click to inspect"
        onClick={() => {}}
      >
        <Hand className="h-4 w-4" />
      </RailButton>
      <RailDivider />
      <RailButton
        testId="region-realms-btn"
        active={realmsOpen}
        disabled={!hasRealms}
        marked={realmsOutdated}
        label="Settlements"
        hotkey="K"
        description={
          hasRealms
            ? "Edit regional towns, villages, and generation settings"
            : "Generate Realms on the world map first"
        }
        onClick={onToggleRealms}
      >
        <Crown className="h-4 w-4" />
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
        description="Show or hide the climate or settlement you clicked"
        onClick={onToggleInspector}
      >
        <PanelRight className="h-4 w-4" />
      </RailButton>
      <ShortcutsRailButton testId="region-shortcuts-btn" onClick={onOpenShortcuts} />
    </RailShell>
  );
});
