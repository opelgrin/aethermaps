import { memo } from "react";
import { Hand, Layers, MapPin, MapPinPlus, Move } from "lucide-react";

import type { RegionalTool } from "../../lib/regionalPolitical";
import { RailButton, RailDivider, RailShell, ShortcutsRailButton } from "../ToolRail";

interface RegionRealmsToolRailProps {
  tool: RegionalTool;
  disabled: boolean;
  hasGenerated: boolean;
  layersPopoverOpen: boolean;
  onSelectTool: (tool: RegionalTool) => void;
  onToggleLayersPopover: () => void;
  onOpenShortcuts: () => void;
}

/** Takes the place of the regional tool rail while editing settlements (mirrors `RealmsToolRail`). */
export const RegionRealmsToolRail = memo(function RegionRealmsToolRail({
  tool,
  disabled,
  hasGenerated,
  layersPopoverOpen,
  onSelectTool,
  onToggleLayersPopover,
  onOpenShortcuts,
}: RegionRealmsToolRailProps) {
  const toggle = (target: RegionalTool) =>
    onSelectTool(tool === target ? "inspect" : target);

  return (
    <RailShell label="Regional settlement edit tools" testId="region-realms-tool-rail">
      <RailButton
        testId="region-realm-tool-select"
        active={tool === "inspect"}
        label="Select"
        hotkey="V"
        description="Click a city, town, village, or hamlet to inspect or edit"
        onClick={() => onSelectTool("inspect")}
      >
        <Hand className="h-4 w-4" />
      </RailButton>
      <RailDivider />
      <RailButton
        testId="region-tool-add-town"
        active={tool === "add_town"}
        disabled={disabled}
        label="Add Town"
        hotkey="A"
        description="Click buildable land to found a new regional town"
        onClick={() => toggle("add_town")}
      >
        <MapPinPlus className="h-4 w-4" />
      </RailButton>
      <RailButton
        testId="region-tool-add-village"
        active={tool === "add_village"}
        disabled={disabled}
        label="Add Village"
        hotkey="H"
        description="Click buildable land to found a new regional village or hamlet"
        onClick={() => toggle("add_village")}
      >
        <MapPin className="h-4 w-4" />
      </RailButton>
      <RailButton
        testId="region-tool-move"
        active={tool === "move"}
        disabled={disabled || !hasGenerated}
        label="Move"
        hotkey="M"
        description={
          hasGenerated
            ? "Select a regional town or village and click buildable land to move it"
            : "Generate settlements first"
        }
        onClick={() => toggle("move")}
      >
        <Move className="h-4 w-4" />
      </RailButton>
      <RailDivider />
      <RailButton
        testId="region-layers-btn"
        active={layersPopoverOpen}
        subtleActive
        label="Layers & Overlays"
        hotkey="L"
        description="Switch data layer and map overlays"
        onClick={onToggleLayersPopover}
      >
        <Layers className="h-4 w-4" />
      </RailButton>
      <ShortcutsRailButton testId="region-shortcuts-btn" onClick={onOpenShortcuts} />
    </RailShell>
  );
});
