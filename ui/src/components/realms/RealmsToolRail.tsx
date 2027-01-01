import { memo } from "react";
import { Combine, Flag, Hand, Layers, MapPinPlus, Move } from "lucide-react";

import type { RealmsEditor } from "../../hooks/useRealmsEditor";
import { REALM_TOOL_ORDER } from "../../lib/hotkeys";
import { shortcutLabel } from "../../lib/shortcuts";
import { RailButton, RailDivider, RailShell, ShortcutsRailButton } from "../ToolRail";

const TOOL_ICONS = { add: MapPinPlus, move: Move, hand_over: Flag, join: Combine };

interface RealmsToolRailProps {
  editor: RealmsEditor;
  /** While the map is being made or changed. */
  disabled: boolean;
  layersPopoverOpen: boolean;
  onToggleLayersPopover: () => void;
  onOpenShortcuts: () => void;
}

/** Takes the place of the tool rail while editing realms. */
export const RealmsToolRail = memo(function RealmsToolRail({
  editor: { tool, toggleTool, canUseTool, canMoveLand },
  disabled,
  layersPopoverOpen,
  onToggleLayersPopover,
  onOpenShortcuts,
}: RealmsToolRailProps) {
  return (
    <RailShell label="Realms edit tools" testId="realms-tool-rail">
      <RailButton
        testId="realm-tool-select"
        active={tool === "select"}
        label="Select"
        hotkey="V"
        description="Click a realm, a province inside it, or a city"
        onClick={() => toggleTool("select")}
      >
        <Hand className="h-4 w-4" />
      </RailButton>
      <RailDivider />
      {REALM_TOOL_ORDER.map(({ tool: id, label, hotkey, description }) => {
        const Icon = TOOL_ICONS[id];
        const isUsable = canUseTool(id);
        return (
          <RailButton
            key={id}
            testId={`realm-tool-${id}`}
            active={tool === id}
            disabled={disabled || !isUsable}
            label={label}
            hotkey={hotkey}
            description={
              isUsable
                ? description
                : canMoveLand
                  ? "Generate realms first"
                  : `Run simulation first (${shortcutLabel("world.simulate")})`
            }
            onClick={() => toggleTool(id)}
          >
            <Icon className="h-4 w-4" />
          </RailButton>
        );
      })}
      <RailDivider />
      <RailButton
        testId="toggle-layers-btn"
        active={layersPopoverOpen}
        subtleActive
        label="Layers & Overlays"
        hotkey="L"
        description="Switch data layer and map overlays"
        onClick={onToggleLayersPopover}
      >
        <Layers className="h-4 w-4" />
      </RailButton>
      <ShortcutsRailButton testId="shortcuts-help-btn" onClick={onOpenShortcuts} />
    </RailShell>
  );
});
