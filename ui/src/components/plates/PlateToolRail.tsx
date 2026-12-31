import { memo } from "react";
import { Hand } from "lucide-react";

import { PLATE_TOOL_ORDER } from "../../lib/hotkeys";
import type { PlateTool } from "../../lib/plates";
import { RailButton, RailDivider, RailShell, ShortcutsRailButton } from "../ToolRail";
import {
  AddContinentIcon,
  AddPlateIcon,
  JoinPlatesIcon,
  SplitPlateIcon,
} from "../ui/PlateToolIcons";

const TOOL_ICONS = {
  add: AddPlateIcon,
  continent: AddContinentIcon,
  split: SplitPlateIcon,
  join: JoinPlatesIcon,
};

interface PlateToolRailProps {
  tool: PlateTool;
  /** While the terrain is being built. */
  disabled: boolean;
  onToggleTool: (tool: PlateTool) => void;
  onOpenShortcuts: () => void;
}

/** Takes the place of the tool rail while plates are being edited. */
export const PlateToolRail = memo(function PlateToolRail({
  tool,
  disabled,
  onToggleTool,
  onOpenShortcuts,
}: PlateToolRailProps) {
  return (
    <RailShell label="Plate tools" testId="plate-tool-rail">
      <RailButton
        testId="plate-tool-select"
        active={tool === "select"}
        label="Select Plates"
        hotkey="V"
        description="Click a plate to change it, or a line to see what happens there"
        onClick={() => {
          if (tool !== "select") onToggleTool("select");
        }}
      >
        <Hand className="h-4 w-4" />
      </RailButton>
      {PLATE_TOOL_ORDER.map(({ tool: id, label, hotkey, description }) => {
        const Icon = TOOL_ICONS[id];
        return (
          <RailButton
            key={id}
            testId={`plate-tool-${id}`}
            active={tool === id}
            disabled={disabled}
            label={label}
            hotkey={hotkey}
            description={description}
            onClick={() => onToggleTool(id)}
          >
            <Icon className="h-4 w-4" />
          </RailButton>
        );
      })}
      <RailDivider />
      <ShortcutsRailButton testId="shortcuts-help-btn" onClick={onOpenShortcuts} />
    </RailShell>
  );
});
